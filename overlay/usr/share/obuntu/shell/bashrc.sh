# Obuntu AI-First Shell Environment (sourced from ~/.bashrc)
export EDITOR="nvim"
export VISUAL="nvim"
export PAGER="less -FRX"

# Ubuntu executable name compatibility shims
command -v batcat >/dev/null 2>&1 && alias bat="batcat"
command -v fdfind >/dev/null 2>&1 && alias fd="fdfind"

# Obuntu ergonomic aliases
if command -v eza >/dev/null 2>&1; then
  alias ls="eza --group-directories-first --icons=auto"
  alias ll="eza -lah --group-directories-first --icons=auto"
  alias lt="eza --tree --level=2 --icons=auto"
fi
# grep stays GNU grep (rg rejects grep flags like -E); use rg directly for ripgrep
alias grep="grep --color=auto"
alias g="git"
alias lg="lazygit"
alias ld="lazydocker"
alias diag="obuntu-diag"
alias ceplus="obuntu-diag --ai"
alias tdl="obuntu-dev layout"          # tmux dev layout: editor | AI agent | shell
alias fip="obuntu-dev forward"         # fip <host> <port...>: forward remote ports to 127.0.0.1
alias new="obuntu-scaffold"            # new app|service|plugin|theme <name>
alias pilot="obuntu-computer run"      # AI desktop control with live HUD & instant takeover
alias guide="obuntu-computer guide"    # Visual Co-Pilot: on-screen highlights without moving mouse

# AI-First zero-RAM shell helpers (invoke local/hybrid AI only when called)
ai() {
  if [[ $# -eq 0 ]]; then
    obuntu-ai status
    return
  fi
  local res cmd_line
  res="$(obuntu-ai ask --cmd "$*")"
  printf '%s\n' "$res"
  cmd_line="$(printf '%s\n' "$res" | sed -n 's/^CMD:[[:space:]]*//p' | head -n1 | tr -d '`')"
  if [[ -n "$cmd_line" ]]; then
    read -r -p "Run this command? [y/N] " ans
    if [[ "$ans" =~ ^[Yy]$ ]]; then
      eval "$cmd_line"
    fi
  fi
}

wtf() {
  local last_cmd
  last_cmd="$(fc -ln -1 2>/dev/null | sed 's/^[[:space:]]*//')"
  if [[ -z "$last_cmd" ]]; then
    echo "No previous command in history."
    return 1
  fi
  obuntu-ai ask "My previous Linux command on Ubuntu 26.04 failed or behaved unexpectedly: \`${last_cmd}\`. Explain likely causes and the safest fix concisely."
}

# Intelligent directory navigation, prompt & env hooks
command -v starship >/dev/null 2>&1 && eval "$(starship init bash)"
command -v zoxide >/dev/null 2>&1 && eval "$(zoxide init bash)"
command -v direnv >/dev/null 2>&1 && eval "$(direnv hook bash)"
if [[ -f /usr/share/doc/fzf/examples/key-bindings.bash ]]; then
  source /usr/share/doc/fzf/examples/key-bindings.bash
fi
