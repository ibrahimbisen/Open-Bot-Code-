FROM oven/bun:1.4.2-alpine
WORKDIR /app
COPY package.json bun.lock bunfig.toml ./
COPY patches ./patches
COPY packages ./packages
COPY remote/api/package.json ./remote/api/package.json
COPY apps/auth-api ./apps/auth-api
RUN bun install --production --ignore-scripts --frozen-lockfile --filter @codebot/auth-api \
  && rm -rf /root/.bun/install/cache \
  && mkdir -p /data \
  && chown bun:bun /data
ENV NODE_ENV=production
ENV ACCOUNT_DATA_DIR=/data
USER bun
WORKDIR /app/apps/auth-api
EXPOSE 3100
HEALTHCHECK --interval=15s --timeout=3s --retries=3 CMD bun -e 'const port=process.env.ACCOUNT_PORT||"3100";const r=await fetch("http://127.0.0.1:"+port+"/health/ready");process.exit(r.ok?0:1)'
ARG CODEBOT_SOURCE_COMMIT=unknown
ENV CODEBOT_SOURCE_COMMIT=$CODEBOT_SOURCE_COMMIT
ENTRYPOINT ["bun", "--no-env-file", "src/bun/server.ts"]
