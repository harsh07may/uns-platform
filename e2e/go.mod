module uns/e2e

go 1.24.0

require (
	github.com/eclipse/paho.golang v0.22.0
	github.com/jackc/pgx/v5 v5.7.2
	uns/gateway v0.0.0-00010101000000-000000000000
)

require (
	github.com/gorilla/websocket v1.5.3 // indirect
	github.com/jackc/pgpassfile v1.0.0 // indirect
	github.com/jackc/pgservicefile v0.0.0-20240606120523-5a60cdf6a761 // indirect
	golang.org/x/crypto v0.31.0 // indirect
	golang.org/x/net v0.27.0 // indirect
	golang.org/x/text v0.21.0 // indirect
)

replace uns/gateway => ../gateway
