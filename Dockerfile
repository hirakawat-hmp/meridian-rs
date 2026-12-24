FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p meridian-mcp

FROM debian:trixie-slim
COPY --from=build /src/target/release/meridian-mcp /usr/local/bin/
RUN install -d -o 1000 /data
USER 1000
ENV MERIDIAN_HOME=/data
VOLUME /data
EXPOSE 47800
ENTRYPOINT ["meridian-mcp"]
CMD ["serve", "0.0.0.0:47800"]
