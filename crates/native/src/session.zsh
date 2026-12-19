if [[ -n $ZSH_VERSION && -o interactive && -z ${_arke_active:-} ]] && command -p -v base64 >/dev/null && command -p -v tr >/dev/null; then
autoload -Uz add-zsh-hook; _arke_active=1; _arke_seq=0; _arke_line=; _arke_dir=;
_arke_b64(){ builtin printf %s "$1" | command -p base64 | command -p tr -d '\r\n'; };
_arke_before(){ _arke_line=$1; _arke_dir=$PWD; };
_arke_prompt(){ local rc=$? ok=0; ((rc==0)) && ok=1;
if [[ -n $_arke_line && ${#_arke_line} -le 512 && $_arke_line != *$'\n'* ]]; then
((_arke_seq+=1)); builtin printf '\033]7;file://__TOKEN__.cmd/%d:%d:0:%s:%s\007' "$_arke_seq" "$ok" "$(_arke_b64 "$_arke_dir")" "$(_arke_b64 "$_arke_line")"; fi;
_arke_line=; builtin printf '\033]7;file://__TOKEN__.pwd/%s\007' "$(_arke_b64 "$PWD")"; return "$rc"; };
add-zsh-hook preexec _arke_before; add-zsh-hook precmd _arke_prompt; fi
