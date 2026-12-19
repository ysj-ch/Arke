if [[ -n $BASH_VERSION && $- == *i* && -o history && -z ${_arke_active:-} ]] && command -p -v base64 >/dev/null && command -p -v tr >/dev/null; then
_arke_active=1; _arke_seq=0; _arke_last=; _arke_dir=;
_arke_b64(){ builtin printf %s "$1" | command -p base64 | command -p tr -d '\r\n'; };
_arke_prompt(){ local rc=$? n row line ok=0 here; ((rc==0)) && ok=1;
here=$(_arke_b64 "$PWD");
if [[ -o history ]]; then row=$(HISTTIMEFORMAT= builtin history 1);
if [[ $row =~ ^[[:space:]]*([0-9]+)[*[:space:]][[:space:]](.*)$ ]]; then
n=${BASH_REMATCH[1]}; line=${BASH_REMATCH[2]};
if [[ -n $_arke_last && $n -gt $_arke_last && ${#line} -le 512 && $line != *'_arke_prompt'* && $line != *$'\n'* ]]; then
((_arke_seq+=1)); builtin printf '\033]7;file://__TOKEN__.cmd/%d:%d:0:%s:%s\007' "$_arke_seq" "$ok" "$_arke_dir" "$(_arke_b64 "$line")"; fi;
_arke_last=$n; fi; else _arke_last=; fi;
_arke_dir=$here; builtin printf '\033]7;file://__TOKEN__.pwd/%s\007' "$here"; return "$rc"; };
if (( BASH_VERSINFO[0]>5 || (BASH_VERSINFO[0]==5 && BASH_VERSINFO[1]>=1) )); then PROMPT_COMMAND=(_arke_prompt "${PROMPT_COMMAND[@]}"); else PROMPT_COMMAND="_arke_prompt; ${PROMPT_COMMAND:-:}"; fi; fi
