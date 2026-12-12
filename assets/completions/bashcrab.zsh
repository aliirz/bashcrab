#compdef bashcrab

_bashcrab_completion() {
  eval $(env _TYPER_COMPLETE_ARGS="${words[1,$CURRENT]}" _BASHCRAB_COMPLETE=complete_zsh bashcrab)
}

compdef _bashcrab_completion bashcrab
