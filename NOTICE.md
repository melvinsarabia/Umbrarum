# Umbrarum notices

Copyright 2026 Umbrarum contributors.

Original Umbrarum source code, tests, examples and documentation are
available under either the [MIT license](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.

## Design influences

- [DrissionPage](https://github.com/g1879/DrissionPage) informed the idea
  of moving deliberately between browser and HTTP workflows.
- [curl_cffi](https://github.com/lexiforest/curl_cffi) informed the focus
  on reusable HTTP sessions and an approachable request API.

Umbrarum is an independent implementation. Neither project is included in
the crate. Umbrarum does not implement their APIs or promise identical
transport behavior.

## External components

The library communicates with separately supplied [Obscura](https://github.com/h4ckf0r0day/obscura)
and [Google Chrome](https://www.google.com/chrome/) executables using the
[Chrome DevTools Protocol](https://chromedevtools.github.io/devtools-protocol/).
No browser binary, V8 distribution or generated protocol schema is bundled.
The optional downstream Obscura patch has its own notice and license in the
source checkout and is excluded from the crate.

Cargo dependencies retain their own terms. The [dependency inventory](docs/DEPENDENCIES.md)
records the versions and declarations reviewed with this source release.
Review the actual dependency graph and include applicable notices when
redistributing a build. Browser names and other trademarks belong to their
respective owners. No affiliation or endorsement is implied.
