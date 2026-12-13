#!/bin/bash
set -eu
mkdir -p /trial/.claude /trial/.codex /trial/logs
if [ -f /login ]; then
    install -m 600 /login "/trial/$1"
fi
chown -R 1000:1000 /trial /app
chmod -R u+rwX /app
if ! id -nu 1000 >/dev/null 2>&1; then
    echo 'runner:x:1000:1000::/trial:/bin/bash' >> /etc/passwd
fi
python3 -I /tools/egress.py &
export PATH="/tools:$PATH" HOME=/trial AGORA_HOME=/trial/agora
export HTTPS_PROXY=http://127.0.0.1:8090 NO_PROXY=localhost,127.0.0.1
export SSL_CERT_FILE=/tools/ca.pem NODE_EXTRA_CA_CERTS=/tools/ca.pem
export GIT_EXEC_PATH=/tools GIT_CONFIG_NOSYSTEM=1 GIT_TEMPLATE_DIR=/trial/empty
mkdir -p /trial/empty
exec python3 -I /tools/agent.py
