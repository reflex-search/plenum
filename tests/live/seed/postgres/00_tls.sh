#!/bin/bash
# Turns TLS on, with certificates made fresh for each container. The certificate names only
# `localhost`, so a client that connects to 127.0.0.1 and checks the host name must refuse it.
# The suite reads the two CA certificates with pg_read_file. The server starts again after the
# seed, which is when it reads this configuration.
set -euo pipefail

cd "$PGDATA"
for ca in ca other_ca; do
    openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=plenum $ca" \
        -keyout "$ca.key" -out "$ca.pem"
done
openssl req -newkey rsa:2048 -nodes -subj "/CN=server" -keyout server.key -out server.csr
openssl x509 -req -in server.csr -days 30 -CA ca.pem -CAkey ca.key -CAcreateserial \
    -extfile <(echo "subjectAltName=DNS:localhost") -out server.crt
chmod 600 ./*.key
echo "ssl = on" >> postgresql.conf
