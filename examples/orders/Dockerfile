FROM node:24-alpine AS base
WORKDIR /app
USER node
HEALTHCHECK NONE

FROM base AS pricing
COPY --chown=node:node pricing.ts ./
CMD ["node", "pricing.ts"]

FROM base AS checkout
COPY --chown=node:node checkout.ts ./
CMD ["node", "checkout.ts"]
