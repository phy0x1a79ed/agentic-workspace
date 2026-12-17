#!/bin/sh
# UBC openconnect dialer. Runs in the foreground under supervisor; when
# openconnect exits, the kill-switch tears the container down (see
# supervisord.conf). Reads everything from env injected by the vpn service:
#   UBC_SERVER, UBC_USER, UBC_PASSWORD   — primary credentials
#
# The Duo push this dial triggers is auto-approved by the local awm `2fa`
# service: the host-side `vpn_up` arms a `2fa_burst device=<twofa_device>` on the
# gateway right before we start (see container.py). No in-container 2FA call —
# the container can't reach the host gateway before the tunnel is up.
set -eu

# MTU tune to avoid fragmentation on the Cisco ASA endpoint (vpn_bounce lesson).
ip link set dev eth0 mtu 1400 2>/dev/null || true

# --- dial ---------------------------------------------------------------------
# The user's `@app` suffix makes the server send the Duo push, so the password is
# the only answer it asks for. Feed nothing after it: a refused password prompts
# again, and any further line would go out as a second failed login on the account.
# exec, so supervisor's stop signal (SIGINT) reaches openconnect, which logs the
# session out on SIGINT.
echo "[dial] connecting to $UBC_SERVER as $UBC_USER"
exec openconnect "$UBC_SERVER" --user="$UBC_USER" --passwd-on-stdin <<EOF
$UBC_PASSWORD
EOF
