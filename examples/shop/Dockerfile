FROM node:24-alpine

WORKDIR /app
COPY --chown=node:node package.json package-lock.json ./
RUN --mount=type=secret,id=cargo_ca \
    if [ -f /run/secrets/cargo_ca ]; then \
      export NODE_EXTRA_CA_CERTS=/run/secrets/cargo_ca; \
    fi && npm ci --ignore-scripts --no-audit --no-fund --cache=/tmp/chaosys-npm \
    && rm -rf /tmp/chaosys-npm
COPY --chown=node:node *.ts ./

USER node
CMD ["node", "orders.ts"]
