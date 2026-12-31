# Obscura integration notice

This directory includes a patch against
[Obscura v0.3.0](https://github.com/h4ckf0r0day/obscura/tree/3714d27a5fd620052bc95f129dd0ce218a858291)
by the Obscura contributors. The patch contains context from upstream source.
The included [Apache License, Version 2.0](LICENSE-APACHE) applies to that
source and the modified Obscura files. The upstream source and project names
remain their respective owners' work. This is an independent downstream patch.

The Umbrarum contributors modified the network cookie jar, document redirect
tracking, browser page state, script request history and CDP event and cookie
handlers, and added tests. Each affected source file carries a modification
notice. Original Umbrarum contributions are available separately under
MIT OR Apache-2.0. No upstream code is relicensed under MIT.

This directory contains no executable or bundled runtime. If distributing a
built engine, review its dependencies, licenses and notices for that build.
