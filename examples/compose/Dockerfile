FROM node:24-alpine AS base
WORKDIR /app
USER node
HEALTHCHECK NONE

FROM base AS catalog
COPY --chown=node:node catalog.ts ./
CMD ["node", "catalog.ts"]

FROM base AS pricing
COPY --chown=node:node pricing.ts ./
CMD ["node", "pricing.ts"]
