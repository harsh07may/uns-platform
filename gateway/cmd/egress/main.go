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
	"uns/gateway/internal/egress"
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

	service := &egress.Service{}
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
	willTopic, will := health.Will(settings.GatewayID)
	client, err := mqtt.Connect(ctx, mqtt.Options{
		URL:           settings.MQTTURL,
		ClientID:      settings.GatewayID,
		CAFile:        settings.CAFile,
		CertFile:      settings.CertFile,
		KeyFile:       settings.KeyFile,
		Will:          &mqtt.Will{Topic: willTopic, Payload: will},
		Subscriptions: []string{config.DesiredTopic(settings.GatewayID)},
		OnMessage: func(topic string, payload []byte) {
			if topic != config.DesiredTopic(settings.GatewayID) {
				return
			}
			select {
			case desired <- payload:
			case <-ctx.Done():
			}
		},
	})
	if err != nil {
		return err
	}

	server := &http.Server{Addr: settings.MetricsAddr, Handler: endpoints(), ReadHeaderTimeout: 5 * time.Second}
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
			} else if err := publish(ctx, client, config.ReportedTopic(settings.GatewayID), b); err != nil {
				slog.Error("publishing the configuration report", "error", err)
			}
		case <-ctx.Done():
			slog.Info("stopping")
			<-healthDone
			return goodbye(client, server, settings.GatewayID)
		}
	}
}

func publish(ctx context.Context, client *mqtt.Client, topic string, payload []byte) error {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	return client.Publish(ctx, topic, payload, true)
}

// goodbye says offline itself, because after a clean disconnect the broker
// does not publish the will.
func goodbye(client *mqtt.Client, server *http.Server, id string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if payload, err := health.OfflinePayload(); err == nil {
		if err := client.Publish(ctx, health.Topic(id), payload, true); err != nil {
			slog.Warn("publishing the offline health message", "error", err)
		}
	}
	_ = server.Shutdown(ctx)
	if err := client.Disconnect(ctx); err != nil {
		slog.Warn("disconnecting from the broker", "error", err)
	}
	return nil
}

func endpoints() http.Handler {
	mux := http.NewServeMux()
	mux.HandleFunc("/healthz", func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte("ok\n"))
	})
	return mux
}
