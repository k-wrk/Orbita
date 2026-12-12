#!/usr/bin/env bash
# Starts PostgreSQL in Docker, then runs the app with the `dev` profile.
#
# PostgreSQL listens on 127.0.0.1:5433, not 5432, so it never collides with a PostgreSQL
# installed on your machine. The data lives in the `__NAME__-pgdata` volume and survives
# `just down`. The credentials below are for local development only.
set -euo pipefail

cd "$(dirname "$0")/.."

NAME="__NAME__-postgres"
PORT=5433
DB="__DB__"
USER_NAME="orbita"
PASSWORD="orbita"

if ! command -v docker >/dev/null 2>&1; then
    echo "docker is required for 'just up'. Without it, 'just dev' runs on SQLite." >&2
    exit 1
fi

if [ -z "$(docker ps -q -f "name=^${NAME}$")" ]; then
    if [ -n "$(docker ps -aq -f "name=^${NAME}$")" ]; then
        docker start "$NAME" >/dev/null
    else
        docker run -d --name "$NAME" \
            -e POSTGRES_USER="$USER_NAME" \
            -e POSTGRES_PASSWORD="$PASSWORD" \
            -e POSTGRES_DB="$DB" \
            -p "127.0.0.1:${PORT}:5432" \
            -v "__NAME__-pgdata:/var/lib/postgresql/data" \
            postgres:16-alpine >/dev/null
    fi
fi

printf 'Waiting for PostgreSQL'
for _ in $(seq 1 30); do
    if docker exec "$NAME" pg_isready -U "$USER_NAME" -d "$DB" >/dev/null 2>&1; then
        echo " ready."
        break
    fi
    printf '.'
    sleep 1
done
docker exec "$NAME" pg_isready -U "$USER_NAME" -d "$DB" >/dev/null 2>&1 || {
    echo " PostgreSQL did not become ready in 30s." >&2
    exit 1
}

export APP_ENV=dev
export DATABASE_URL="postgres://${USER_NAME}:${PASSWORD}@127.0.0.1:${PORT}/${DB}"

ob db migrate
exec ob run dev
