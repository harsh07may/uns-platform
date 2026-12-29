// Command egress sends part of the tree to other systems. What it sends, and
// where, is drawn in the console and arrives from the control API as a
// retained configuration, the same way a runtime gets its own.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"

	"uns/gateway/internal/bootstrap"
	"uns/gateway/internal/config"
	"uns/gateway/internal/contracts"
	"uns/gateway/internal/discover"
	"uns/gateway/internal/egress"
	"uns/gateway/internal/egress/dest"
	"uns/gateway/internal/health"
	"uns/gateway/mqtt"
)

func main() {
	slog.SetDefault(slog.New(slog.NewJSONHandler(os.Stderr, nil)))
	if err := run(); err != nil {
		slog.Error("egress stopped", "error", err)
		os.Exit(1)
	}
}

func run() error {
	// The settings are a runtime's, under the same names: it is another
	// client of the same broker with a certificate, a key and a directory.
	settings, err := bootstrap.FromEnv()
	if err != nil {
		return err
	}
	site := os.Getenv("SITE")
	if site == "" {
		return errors.New("missing required environment variable: SITE")
	}
	if err := os.MkdirAll(settings.DataDir, 0o700); err != nil {
		return fmt.Errorf("create data dir %s: %w", settings.DataDir, err)
	}
	slog.Info("starting", "broker", settings.MQTTURL, "site", site, "version", health.Version)

	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()

	service := egress.New(settings.DataDir, func(d contracts.Destination, f contracts.RouteFormat) (egress.Destination, error) {
		return dest.Open(d, f, settings.PasswordKey)
	})
	defer service.Close()
	document := egress.Document(settings.DataDir, site)
	running, err := document.Load()
	if err != nil {
		return err
	}
	if running != nil {
		if err := document.Check(running); err != nil {
			slog.Error("the cached configuration is no longer valid; waiting for a new one",
				"revision", running.Revision, "error", err)
			running = nil
		} else if err := service.Apply(running); err != nil {
			return fmt.Errorf("the cached configuration: %w", err)
		}
	}

	// Handed over rather than handled where they arrive: the first can come
	// before Connect has returned the client that answers it.
	desired := make(chan []byte, 16)
	trials := make(chan []byte, 16)
	requests := discover.RequestTopic(settings.GatewayID)
	willTopic, will := health.Will(settings.GatewayID)
	// The connections outlive ctx, so that the service can still say it is
	// going offline, and deal with what it has already taken in.
	connected := context.WithoutCancel(ctx)
	client, err := mqtt.Connect(connected, mqtt.Options{
		URL:           settings.MQTTURL,
		ClientID:      settings.GatewayID,
		CAFile:        settings.CAFile,
		CertFile:      settings.CertFile,
		KeyFile:       settings.KeyFile,
		Will:          &mqtt.Will{Topic: willTopic, Payload: will},
		Subscriptions: []string{config.DesiredTopic(settings.GatewayID), requests},
		OnMessage: func(topic string, payload []byte) {
			to := desired
			if topic == requests {
				to = trials
			}
			select {
			case to <- payload:
			case <-ctx.Done():
			}
		},
	})
	if err != nil {
		return err
	}
	// The tree has a connection of its own, because the broker keeps what that
	// one has not acknowledged. A configuration or a test must not come again.
	tree, err := mqtt.Connect(connected, mqtt.Options{
		URL:      settings.MQTTURL,
		ClientID: settings.GatewayID + "-tree",
		CAFile:   settings.CAFile,
		CertFile: settings.CertFile,
		KeyFile:  settings.KeyFile,
		Session:  service.Session(),
	})
	if err != nil {
		return err
	}
	treeDone := make(chan struct{})
	go func() {
		defer close(treeDone)
		service.Run(ctx, egress.Tree{Client: tree, Site: site})
	}()

	server := &http.Server{Addr: settings.MetricsAddr, Handler: endpoints(service), ReadHeaderTimeout: 5 * time.Second}
	go func() {
		if err := server.ListenAndServe(); err != nil && !errors.Is(err, http.ErrServerClosed) {
			slog.Error("metrics endpoint", "addr", settings.MetricsAddr, "error", err)
		}
	}()
	healthDone := make(chan struct{})
	go func() {
		defer close(healthDone)
		_ = health.Keep(ctx, client, settings.GatewayID, service.Health, service.State)
	}()

	for {
		select {
		case payload := <-desired:
			next, report := document.Handle(payload, running, service.Apply)
			running = next
			if report.Status == "" {
				continue // the one already running, delivered again on a reconnect
			}
			slog.Info("desired configuration handled", "revision", report.Revision, "status", report.Status)
			if b, err := json.Marshal(report); err != nil {
				slog.Error("encoding the configuration report", "error", err)
			} else if err := publish(ctx, client, config.ReportedTopic(settings.GatewayID), b, true); err != nil {
				slog.Error("publishing the configuration report", "error", err)
			}
		case request := <-trials:
			go func() {
				answer := egress.Try(ctx, settings.GatewayID, request, func(ctx context.Context, d contracts.Destination) error {
					return dest.Check(ctx, d, settings.PasswordKey)
				})
				if answer == nil {
					return
				}
				if err := publish(ctx, client, discover.ResponseTopic(settings.GatewayID), answer, false); err != nil {
					slog.Error("publishing the answer to a tried destination", "error", err)
				}
			}()
		case <-ctx.Done():
			slog.Info("stopping")
			<-healthDone
			<-treeDone
			return goodbye(client, tree, server, settings.GatewayID)
		}
	}
}

func publish(ctx context.Context, client *mqtt.Client, topic string, payload []byte, retain bool) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return client.Publish(ctx, topic, payload, retain)
}

// goodbye says offline itself, because after a clean disconnect the broker
// does not publish the will.
func goodbye(client, tree *mqtt.Client, server *http.Server, id string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if payload, err := health.OfflinePayload(); err == nil {
		if err := client.Publish(ctx, health.Topic(id), payload, true); err != nil {
			slog.Warn("publishing the offline health message", "error", err)
		}
	}
	_ = server.Shutdown(ctx)
	if err := errors.Join(client.Disconnect(ctx), tree.Disconnect(ctx)); err != nil {
		slog.Warn("disconnecting from the broker", "error", err)
	}
	return nil
}

func endpoints(service *egress.Service) http.Handler {
	mux := http.NewServeMux()
	mux.Handle("/metrics", service.Metrics())
	mux.HandleFunc("/healthz", func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte("ok\n"))
	})
	return mux
}
