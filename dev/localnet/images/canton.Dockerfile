# Canton's open-source release, laid out as Splice's LocalNet expects its canton image.
# Used only where the published image can't be downloaded: see dev/localnet/README.md.
FROM eclipse-temurin:21-jdk-noble
COPY canton /app/canton
COPY extra.conf /app/extra.conf
WORKDIR /app
RUN useradd --uid 1001 nonroot && chown nonroot /app
USER nonroot
ENTRYPOINT ["/app/canton/bin/canton", "daemon", "--no-tty", "--log-file-appender=off", "--log-level-stdout=INFO", "--config", "/app/app.conf", "--config", "/app/extra.conf"]
