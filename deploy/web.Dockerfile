# The console, built and served.
#
# Like every other image here, it packages what the host built: the build
# sandbox gives containers no route to a package registry, so `npm ci` inside
# the container would fail the same way `cargo build` does. `make web-image`
# builds a copy of web/ in build/web first -- the Makefile says why it is a
# copy -- and this packages its dist.
#
# nginx serves the bundle and proxies /v1 to the control API, so the console
# reaches its API on its own origin; see deploy/web/nginx.conf.
FROM nginx:1.27.3-alpine

COPY deploy/web/nginx.conf /etc/nginx/conf.d/default.conf
COPY build/web/dist /usr/share/nginx/html
