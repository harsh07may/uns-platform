# The console, built in the container and served by nginx, which also proxies
# /v1 to the control API; see deploy/web/nginx.conf.
FROM node:22-bookworm-slim AS build
WORKDIR /src
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci
COPY web .
RUN npm run build

FROM nginx:1.27.3-alpine
COPY deploy/web/nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=build /src/dist /usr/share/nginx/html
