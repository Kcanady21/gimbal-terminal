
# Tab in Gimbal Terminal's command box. It presses a key that no keyboard has, and
# a copy of this shell reads a question from one pipe and answers through another.
# So the answer comes from a shell that knows what this one does, and this one is
# free at once. Nothing the copy does changes this shell.
__gterm_tab() {
  local status=$?
  ( __gterm_words 2>/dev/null <@PIPE@.ask >@PIPE@.say & )
  return "$status"
}

__gterm_words() {
  printf 'copy %s\n' "$BASHPID"
  set +eu +o posix
  shopt -s extglob
  shopt -u failglob
  IFS=$' \t\n'
  bind 'set completion-ignore-case on'
  # Some cut what they say about a word to fit in the window.
  shopt -u checkwinsize
  COLUMNS=1000
  local kind piece plain count i
  IFS= read -r -t 2 kind || return
  IFS= read -r piece
  IFS= read -r plain
  IFS= read -r COMP_LINE
  IFS= read -r count
  COMP_WORDS=()
  for ((i = 0; i < count; i++)); do IFS= read -r "COMP_WORDS[i]"; done
  printf -v piece %b "$piece"
  printf -v plain %b "$plain"
  printf -v COMP_LINE %b "$COMP_LINE"
  for i in "${!COMP_WORDS[@]}"; do printf -v "COMP_WORDS[i]" %b "${COMP_WORDS[i]}"; done

  local -A how=() folders=()
  local -a found=() some=()
  # The real one works only while readline completes.
  compopt() {
    while (($#)); do
      case $1 in
        -o) how[$2]=1 && shift ;;
        +o) unset -v "how[$2]" && shift ;;
      esac
      shift
    done
  }

  case $kind in
    command)
      for i in alias keyword function builtin command; do
        mapfile -t some < <(compgen -A "$i" -- "$plain")
        # Functions with a `_` are for other functions.
        [[ $i == function && $plain != _* ]] && some=("${some[@]##_*}")
        found+=("${some[@]/#/$i }")
      done
      if [[ $plain == */* ]]; then
        how[filenames]=1
        found=("${found[@]#command }")
      fi
      ;;
    variable) mapfile -t found < <(__gterm_compgen -v -- "$plain") ;;
    file) __gterm_files ;;
    argument) __gterm_argument ;;
  esac

  if [[ ${how[filenames]-} ]]; then
    while IFS= read -r i; do folders[$i]=1; done < <(compgen -d -- "$plain")
  fi
  if ((${#found[@]} > 4000)); then
    how[more]=1
    found=("${found[@]:0:4000}")
  fi
  printf 'how %s\n' "${!how[*]}"
  for i in "${found[@]}"; do
    [[ $i ]] || continue
    if [[ $kind == command && $i == *' '* ]]; then
      printf '%s\n' "$i"
    elif [[ ${folders[$i]-} || (${how[filenames]-} && -d ${i/#\~\//$HOME/}) ]]; then
      printf 'folder %s\n' "$i"
    elif [[ ${how[filenames]-} ]]; then
      printf 'file %s\n' "$i"
    else
      printf 'word %s\n' "${i//$'\n'/ }"
    fi
  done
  printf 'end\n'
}

# `compgen`, for what can be about variables. Those of the functions here aren't the
# person's: unset from in here, they are gone, and any they hid are back.
__gterm_compgen() {
  shopt -u localvar_unset
  unset -v kind piece plain count i how folders found some \
    name spec before function tries parts rest \
    COMP_LINE COMP_WORDS COMP_CWORD COMP_POINT COMP_TYPE COMP_KEY COMPREPLY
  compgen "$@"
}

__gterm_files() {
  how[filenames]=1
  if [[ $plain == \~* && $plain != */* ]]; then
    mapfile -t found < <(compgen -u -P '~' -- "${plain:1}")
  else
    mapfile -t found < <(compgen -f -- "$plain")
  fi
}

# As bash itself goes about it: what `complete` was told for the command, then for
# its name without the folder, then for any command. That last one loads what a
# package has installed for it, and says 124 to be asked again.
__gterm_argument() {
  local name=${COMP_WORDS[0]} spec before= function= tries=0
  local -a parts=() rest=()
  if ! complete -p -- "$name" >/dev/null && [[ ${BASH_ALIASES[$name]-} ]]; then
    # An alias is completed as what it stands for.
    read -ra some <<<"${BASH_ALIASES[$name]}"
    if [[ ${some[0]} != "$name" && ${some[0]} != *[=\$\`\"\'\(]* ]]; then
      COMP_LINE="${some[*]}${COMP_LINE#"$name"}"
      COMP_WORDS=("${some[@]}" "${COMP_WORDS[@]:1}")
      name=${some[0]}
    fi
  fi
  COMP_CWORD=$((${#COMP_WORDS[@]} - 1))
  COMP_POINT=${#COMP_LINE}
  COMP_TYPE=9
  COMP_KEY=9
  ((COMP_CWORD)) && before=${COMP_WORDS[COMP_CWORD - 1]}
  while ((tries++ < 5)); do
    spec=$(complete -p -- "$name" || complete -p -- "${name##*/}" || complete -p -D) || break
    eval "parts=($spec)"
    how=() function= rest=()
    for ((i = 1; i < ${#parts[@]}; i++)); do
      case ${parts[i]} in
        -o) how[${parts[++i]}]=1 ;;
        -F) function=${parts[++i]} ;;
        -[ACGPSWX]) rest+=("${parts[i]}" "${parts[++i]}") ;;
        -[DEI] | --) ;;
        -*) rest+=("${parts[i]}") ;;
      esac
    done
    if [[ $function ]]; then
      COMPREPLY=()
      "$function" "$name" "$piece" "$before" </dev/null >/dev/null
      (($? == 124)) && continue
      found=("${COMPREPLY[@]}")
    fi
    if ((${#rest[@]})); then
      mapfile -t some < <(__gterm_compgen "${rest[@]}" -- "$piece")
      found+=("${some[@]}")
    fi
    break
  done
  # Not every completion finds a file whose path has a variable or a space in it.
  if ((${#found[@]} == 0)) &&
    [[ -z ${spec-} || ${how[default]-} || ${how[bashdefault]-} || $plain == *[/\~\$\ ]* ]]; then
    __gterm_files
  elif [[ ${how[plusdirs]-} ]] || ((${#found[@]} == 0)) && [[ ${how[dirnames]-} ]]; then
    how[filenames]=1
    mapfile -t some < <(compgen -d -- "$plain")
    found+=("${some[@]}")
  fi
}

for __gterm_keys in emacs vi-insert vi-command; do
  bind -m "$__gterm_keys" -x '"\e[z": __gterm_tab "$_"' 2>/dev/null
done
unset -v __gterm_keys
