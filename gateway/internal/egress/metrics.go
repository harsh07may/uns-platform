package egress

import (
	"net/http"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promhttp"

	"uns/gateway/internal/contracts"
)

var exported = []struct {
	desc  *prometheus.Desc
	kind  prometheus.ValueType
	value func(contracts.RouteHealth) float64
}{
	{describe("waiting", "Messages waiting to be sent."), prometheus.GaugeValue,
		func(r contracts.RouteHealth) float64 { return float64(r.Waiting) }},
	{describe("oldest_waiting_seconds", "How long the oldest of them has waited."), prometheus.GaugeValue,
		func(r contracts.RouteHealth) float64 {
			if r.Oldest == nil {
				return 0
			}
			return time.Since(*r.Oldest).Seconds()
		}},
	{describe("failing", "1 while the destination does not accept messages."), prometheus.GaugeValue,
		func(r contracts.RouteHealth) float64 {
			if r.Error == nil {
				return 0
			}
			return 1
		}},
	{describe("set_aside_total", "Messages the destination refused, which were not sent."), prometheus.CounterValue,
		func(r contracts.RouteHealth) float64 { return float64(r.SetAside) }},
	{describe("dropped_total", "Messages dropped because the queue was full."), prometheus.CounterValue,
		func(r contracts.RouteHealth) float64 { return float64(r.Dropped) }},
}

func describe(name, help string) *prometheus.Desc {
	return prometheus.NewDesc("egress_"+name, help, []string{"route"}, nil)
}

type collector struct{ *Service }

func (c collector) Describe(ch chan<- *prometheus.Desc) {
	for _, e := range exported {
		ch <- e.desc
	}
}

func (c collector) Collect(ch chan<- prometheus.Metric) {
	for key, r := range c.Routes() {
		for _, e := range exported {
			ch <- prometheus.MustNewConstMetric(e.desc, e.kind, e.value(r), key)
		}
	}
}

// Metrics serves how each route is doing to Prometheus.
func (s *Service) Metrics() http.Handler {
	r := prometheus.NewRegistry()
	r.MustRegister(collector{s})
	return promhttp.HandlerFor(r, promhttp.HandlerOpts{})
}
