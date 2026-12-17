#!/bin/sh
# Only the benchmark's literal http://host:port origins are supported.
set -eu
case "$SERVER" in
nginx)
    cat >/tmp/nginx.conf <<EOF_NGINX
pid /tmp/nginx.pid;
error_log stderr;
events {}
http {
    access_log off;
    client_body_temp_path /tmp/body;
    proxy_temp_path /tmp/proxy;
    fastcgi_temp_path /tmp/fastcgi;
    uwsgi_temp_path /tmp/uwsgi;
    scgi_temp_path /tmp/scgi;
    server {
        listen 8080;
        location / { proxy_pass $PRICING_URL; }
    }
}
EOF_NGINX
    exec nginx -c /tmp/nginx.conf -g 'daemon off;'
    ;;
caddy)
    exec caddy reverse-proxy --from :8080 --to "$PRICING_URL"
    ;;
haproxy)
    cat >/tmp/haproxy.cfg <<EOF_HA
listen prices
    bind :8080
    mode http
    timeout connect 2s
    timeout client 5s
    timeout server 5s
    server pricing ${PRICING_URL#http://}
EOF_HA
    exec haproxy -db -f /tmp/haproxy.cfg
    ;;
httpd)
    cat >/tmp/httpd.conf <<EOF_HTTPD
ServerName localhost
Listen 8080
PidFile /tmp/httpd.pid
DefaultRuntimeDir /tmp
ErrorLog /dev/stderr
LoadModule mpm_event_module modules/mod_mpm_event.so
LoadModule unixd_module modules/mod_unixd.so
LoadModule authz_core_module modules/mod_authz_core.so
LoadModule proxy_module modules/mod_proxy.so
LoadModule proxy_http_module modules/mod_proxy_http.so
ProxyPass / $PRICING_URL/
EOF_HTTPD
    exec httpd -DFOREGROUND -f /tmp/httpd.conf
    ;;
traefik)
    cat >/tmp/routes.yml <<EOF_TRAEFIK
http:
  routers:
    prices:
      rule: PathPrefix(\`/\`)
      service: pricing
  services:
    pricing:
      loadBalancer:
        servers:
          - url: "$PRICING_URL"
EOF_TRAEFIK
    exec traefik --entrypoints.web.address=:8080 --providers.file.filename=/tmp/routes.yml \
        --global.checknewversion=false --global.sendanonymoususage=false
    ;;
*) exit 1 ;;
esac
