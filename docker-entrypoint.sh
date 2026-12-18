#!/bin/sh
set -eu

mkdir -p /app/storage/database /app/storage/certs /app/storage/logs

/app/analitics-dashbord migrate --force
exec /app/analitics-dashbord

