# `sandbox-net`

Event: run by `verify`

`sandbox-net relay <socket> <port> -- <command>...` and `sandbox-net probe <what> <where>` serve [the host list](verify.md#the-host-list) of `verify`'s sandbox.
`relay` runs inside `bwrap`: it forwards the loopback `<port>` of the sandbox's network to the proxy's unix `<socket>`, then becomes `<command>`.
`probe` exits 0 where the code reaches `<where>`, `<what>` being `direct`, `unix`, `abstract` or `proxy`; `probe canary <address>` exits 0 only where the sandbox refuses what a host list must.
Neither contains anything by itself, so there is no reason to run them by hand.
