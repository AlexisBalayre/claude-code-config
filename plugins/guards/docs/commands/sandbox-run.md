# `sandbox-run`

Event: run by `verify`

`sandbox-run [KEY=VALUE]... -- <command>` runs a command for [verify's sandbox](verify.md#the-sandbox), which puts the sandbox tool in that command.
It empties the environment but for the terminal, locale and toolchain variables and the pairs given, sets the proxy variables from `VERIFY_PROXY_URL` where `verify` gives it (an argument list would show the password), closes every descriptor past stderr, starts a session of its own, and kills what is left of that process group when the command ends.
On Linux with [a host list](verify.md#the-host-list), a word `@sockets=<folder>` in the command becomes the `bwrap` arguments that cover each unix socket of the host, but those in `<folder>`.
It contains nothing by itself, so there is no reason to run it by hand.
