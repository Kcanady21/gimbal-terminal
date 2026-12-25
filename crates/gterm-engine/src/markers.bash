# SPDX-License-Identifier: GPL-3.0-or-later
# Copied from gimbal-text bdf9adb crates/gt-term/src/markers.bash
# Gimbal Terminal starts bash with this: bash --rcfile <this file> -i. It writes no
# file of yours. @TOKEN@ is random for each shell, so nothing a program prints
# can be taken for one of these markers.
#
# /etc/bashrc has already run by itself. This is where ~/.bashrc would have.
[ -f ~/.bashrc ] && . ~/.bashrc

# Gimbal Terminal doesn't keep a command that starts with a space. Bash's own
# history leaves it out as well then.
case :${HISTCONTROL-}: in
  *:ignorespace:* | *:ignoreboth:*) ;;
  *) HISTCONTROL=${HISTCONTROL:+$HISTCONTROL:}ignorespace ;;
esac

# First of the prompt hooks: it sees the command's own exit code, and gives it
# back so your own hooks see it too. It reports at every prompt, even when bash
# ran nothing (a syntax error, a comment, the first prompt).
__gterm_end() {
  local status=$?
  printf '\e]7717;@TOKEN@;end;%s;%s\a' "$status" "${PWD//[[:cntrl:]]/}"
  return "$status"
}

# Last of the hooks. Gimbal Terminal draws its own prompt, so bash's is only the
# marker, whatever a script (starship, a Python venv) put there. A script can
# also replace or follow these hooks, so each prompt puts them back: first,
# last, and in PS0, around whatever is there now.
__gterm_ready() {
  PS1='\[\e]7717;@TOKEN@;ready\a\]'
  [[ ${PS0-} == *'@TOKEN@;start'* ]] || PS0='\e]7717;@TOKEN@;start\a'${PS0-}
  if [[ ${PROMPT_COMMAND[0]-} != __gterm_end || ${PROMPT_COMMAND[-1]-} != __gterm_ready ]]; then
    local hook hooks=()
    for hook in "${PROMPT_COMMAND[@]}"; do
      [[ -z $hook || $hook == __gterm_end || $hook == __gterm_ready ]] || hooks+=("$hook")
    done
    PROMPT_COMMAND=(__gterm_end "${hooks[@]}" __gterm_ready)
  fi
}

PROMPT_COMMAND=(__gterm_end "${PROMPT_COMMAND[@]}" __gterm_ready)
