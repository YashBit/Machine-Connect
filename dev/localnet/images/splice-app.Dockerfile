# Splice's release, laid out as its LocalNet expects its splice-app image.
# Used only where the published image can't be downloaded: see dev/localnet/README.md.
FROM eclipse-temurin:21-jdk-noble
COPY splice-node /app/splice-node
COPY extra.conf /app/extra.conf
WORKDIR /app
RUN useradd --uid 1001 nonroot && chown nonroot /app && install -d -o nonroot /domain-upgrade-dump
USER nonroot
ENTRYPOINT ["/app/splice-node/bin/splice-node", "daemon", "--no-tty", "--log-file-appender=off", "--log-level-stdout=INFO", "--config", "/app/app.conf", "--config", "/app/extra.conf"]
