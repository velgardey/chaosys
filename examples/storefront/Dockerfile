FROM node:24-alpine AS base
WORKDIR /app
USER node
HEALTHCHECK NONE

FROM base AS stock
COPY --chown=node:node stock.ts ./
HEALTHCHECK --interval=1s --timeout=2s --retries=10 CMD ["node", "-e", "fetch('http://127.0.0.1:48082/items/1').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"]
CMD ["node", "stock.ts"]

FROM base AS storefront
COPY --chown=node:node storefront.ts ./
CMD ["node", "storefront.ts"]
