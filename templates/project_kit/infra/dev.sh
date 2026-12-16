#!/usr/bin/env bash
# Starts PostgreSQL with Docker Compose, then runs the app with the `dev` profile.
#
# PostgreSQL listens on 127.0.0.1:5433, not 5432, so it never collides with a PostgreSQL
# installed on your machine. Data lives in the `pgdata` volume and survives `just down`.
# See docker-compose.yml for the optional Redis and MongoDB services (`just services`).
set -euo pipefail

cd "$(dirname "$0")/.."

PORT=5433
DB="__DB__"
USER_NAME="orbita"
PASSWORD="orbita"

if ! docker compose version >/dev/null 2>&1; then
    echo "Docker Compose v2 is required for 'just up'. Without it, 'just dev' runs on SQLite." >&2
    exit 1
fi

# --wait blocks until the healthcheck in docker-compose.yml passes (pg_isready).
docker compose up -d --wait postgres

export APP_ENV=dev
export DATABASE_URL="postgres://${USER_NAME}:${PASSWORD}@127.0.0.1:${PORT}/${DB}"

ob db migrate --yes
exec ob run dev
