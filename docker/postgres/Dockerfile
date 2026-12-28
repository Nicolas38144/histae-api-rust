FROM postgres:18.7-bookworm@sha256:d010eedf02d9fddccef1645e12d6ea4154b2b412606e130bc2149740613fcbc0

# Keep the rebuild compatible with PostgreSQL 18.7's C headers. The live PGDG
# index drops older revisions, so use the signed historical index for this pin.
ARG POSTGIS_VERSION=3.7.0+dfsg-1.pgdg12+2
RUN set -eu; \
    export DEBIAN_FRONTEND=noninteractive; \
    apt-get -o Acquire::Retries=3 -o APT::Update::Error-Mode=any update; \
    apt-get install -y --no-install-recommends ca-certificates; \
    archive=/etc/apt/sources.list.d/pgdg-archive.list; \
    echo 'deb [signed-by=/usr/local/share/keyrings/postgres.gpg.asc] https://apt-archive.postgresql.org/pub/repos/apt bookworm-pgdg-archive main' > "$archive"; \
    apt-get -o Acquire::Retries=3 -o APT::Update::Error-Mode=any update; \
    apt-get install -y --no-install-recommends \
      "postgresql-18-postgis-3=${POSTGIS_VERSION}" \
      "postgresql-18-postgis-3-scripts=${POSTGIS_VERSION}"; \
    grep -aq DatumGetHeapTupleHeader /usr/lib/postgresql/18/lib/postgis-3.so; \
    rm -f "$archive"; \
    rm -rf /var/lib/apt/lists/*
