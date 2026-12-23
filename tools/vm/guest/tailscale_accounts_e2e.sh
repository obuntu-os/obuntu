#!/bin/bash
# Several Tailscale accounts, inside a throwaway Obuntu VM clone only: add, switch, a cancelled sign-in, remove.
# Needs tailscale (obuntu-tailscale install) and a local Headscale server on 127.0.0.1:8080 with users 1 and 2, so no real account is used.
grep -qi obuntu-datagen-vm /sys/class/dmi/id/product_name || { echo "only in the practice VM"; exit 2; }
T=obuntu-tailscale; bad=0; ck(){ if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: got [$2] want [$3]"; bad=1; fi; }
printf '#!/bin/bash\nif [ "$1" = login ]; then shift; k=; [ -s /tmp/key ] && k="--auth-key=$(cat /tmp/key)"; exec /usr/bin/tailscale login --login-server=http://127.0.0.1:8080 $k "$@"; fi\nexec /usr/bin/tailscale "$@"\n' | sudo tee /usr/local/bin/tailscale >/dev/null
printf '#!/bin/bash\nexec sudo "$@"\n' | sudo tee /usr/local/bin/pkexec >/dev/null; sudo chmod 755 /usr/local/bin/{tailscale,pkexec}
key(){ sudo headscale preauthkeys create --user $1 --reusable -e 1h 2>/dev/null | tail -1 > /tmp/key; }
sel(){ $T accounts | jq -r '.[]|select(.selected)|.account' | sed 's/@.*//'; }
st(){ /usr/bin/tailscale status --json | jq -r .BackendState; }
key 1; timeout 25 $T add-account >/tmp/a1.log 2>&1; echo "add one: $? $(tail -1 /tmp/a1.log)"; for i in 1 2 3 4 5; do [ "$(st)" = Running ] && break; sleep 1; done
A1=$($T accounts | jq -r '.[]|select(.selected)|.id'); ck "first account in use" "$(st)" Running
key 2; timeout 25 $T add-account >/tmp/a2.log 2>&1; echo "add two: $?"; sleep 2
ck "two accounts kept" "$($T accounts | jq length)" 2
A2=$($T accounts | jq -r '.[]|select(.selected)|.id'); ck "the new one is in use" "$([ "$A2" != "$A1" ] && echo yes)" yes
IP2=$(/usr/bin/tailscale ip -4); $T switch-account $A1; sleep 2; ck "switch back, no password" "$($T accounts | jq -r '.[]|select(.selected)|.id') $(st)" "$A1 Running"
ck "address follows the account" "$([ "$(/usr/bin/tailscale ip -4)" != "$IP2" ] && echo yes)" yes
# a sign-in nobody finishes, cancelled from the panel (its parent goes away)
rm -f /tmp/key; (sudo $T root-add-account $USER >/tmp/a3.log 2>&1 & echo $! >/tmp/pid; wait) & sleep 5; echo "during sign-in: $(st), link shown: $(grep -c 'http' /tmp/a3.log)"
sudo pkill -KILL -x -f "sudo $T root-add-account $USER"; for i in $(seq 12); do sleep 1; [ "$(st)" = Running ] && break; done
ck "cancelled sign-in goes back" "$($T accounts | jq -r '.[]|select(.selected)|.id') $(st)" "$A1 Running"; ck "no half account left" "$($T accounts | jq length)" 2
$T switch-account '../x' 2>/dev/null; ck "a bad id is refused" $? 2
/usr/bin/tailscale switch remove $A2 >/dev/null 2>&1 || sudo /usr/bin/tailscale switch remove $A2; ck "remove leaves one" "$($T accounts | jq length)" 1
exit $bad
