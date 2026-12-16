FROM node:24-alpine
WORKDIR /app
COPY --chown=node:node app.ts ./
USER node
CMD ["node", "app.ts"]
