FROM node:24-alpine
WORKDIR /app
COPY --chown=node:node payments.ts provider.ts ./
USER node
CMD ["node", "payments.ts"]
