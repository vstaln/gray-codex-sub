set -u
B=$PWD/target/debug/codex-sub; D=$(mktemp -d)
export GRAY_CODEX_SUB_COMMAND=$PWD/standin/codex STANDIN_LOG=$D/args GRAY_HOME=$D
L='{"id":1,"method":"prompt/context","params":{}}'
echo "== outside a chat"; $B run "one thing"; echo "exit $?"
python3 standin/gray.py $D/k & sleep 1; export GRAY_KIT_SOCK=$D/k GRAY_KIT_TOKEN=tok
echo "== in a chat"; $B run --edits --allow "git push" "do it"; echo "exit $?"; cat $D/k.log
echo "== follow up on stdin"; echo "more" | $B run --continue abc --read-only --model m; echo "exit $?"
echo "== check not accepted"; NO_TRUST=1 $B run "x"; echo "exit $?"
echo "== extras"; $B extras; echo "exit $?"
echo "== nested"; GRAY_HANDED_OVER=1 $B run x; echo "exit $?"
echo "== prompt line"; (echo "$L"; sleep 2) | $B sidecar
touch $D/out; export SIGNED_OUT=$D/out
echo "== signed out"; $B run x; echo "exit $?"; (echo "$L"; sleep 2) | $B sidecar
GRAY_CODEX_SUB_COMMAND= PATH=/usr/bin:/bin $B run x; echo "exit $?"
unset SIGNED_OUT
python3 standin/gray.py $D/i idle & sleep 1
echo "== reply ended"; GRAY_KIT_SOCK=$D/i $B run "late"; echo "exit $?"
echo "== args"; cat $D/args
echo "== stop"; export STANDIN_SLEEP=1
setsid $B run "long" & P=$!; sleep 3; pgrep -fa standin/c | head -3; kill -- -$P; sleep 2; echo "left: $(pgrep -f 'standin/c' | wc -l)"
kill %1 %2
