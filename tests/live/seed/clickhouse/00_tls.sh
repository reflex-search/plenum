#!/bin/bash
# Gives the server an HTTPS port, with certificates made fresh for each container.
# The certificate names only `localhost`, so a client that connects to 127.0.0.1
# and checks the host name must refuse it. The suite reads the client's files
# through the server from its user_files directory.
set -euo pipefail

server=/etc/clickhouse-server/certs
client=/var/lib/clickhouse/user_files
mkdir -p "$server" "$client"

for ca in ca other_ca; do
    openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj "/CN=plenum $ca" \
        -keyout "$server/$ca.key" -out "$client/$ca.pem"
done

sign() { # name, CA, extension
    openssl req -newkey rsa:2048 -nodes -subj "/CN=$1" -keyout "$server/$1.key" -out "$server/$1.csr"
    openssl x509 -req -in "$server/$1.csr" -days 30 -CA "$client/$2.pem" -CAkey "$server/$2.key" \
        -CAcreateserial -extfile <(echo "$3") -out "$server/$1.pem"
}
sign server ca "subjectAltName=DNS:localhost"
sign agent ca "extendedKeyUsage=clientAuth"
sign stranger other_ca "extendedKeyUsage=clientAuth"
cp "$server"/{agent,stranger}.{key,pem} "$client/"
chmod -R a+rX "$server" "$client"
chmod a+r "$server"/* "$client"/*

cat > /etc/clickhouse-server/config.d/tls.xml <<XML
<clickhouse>
    <https_port>8443</https_port>
    <openSSL>
        <server>
            <certificateFile>$server/server.pem</certificateFile>
            <privateKeyFile>$server/server.key</privateKeyFile>
            <caConfig>$client/ca.pem</caConfig>
            <loadDefaultCAFile>false</loadDefaultCAFile>
            <verificationMode>relaxed</verificationMode>
        </server>
    </openSSL>
</clickhouse>
XML
