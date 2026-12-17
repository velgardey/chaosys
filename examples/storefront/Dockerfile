FROM node:24-alpine AS base
WORKDIR /app
USER node
HEALTHCHECK NONE

FROM base AS stock
COPY --chown=node:node stock.ts ./
CMD ["node", "stock.ts"]

FROM base AS storefront
COPY --chown=node:node storefront.ts ./
CMD ["node", "storefront.ts"]
