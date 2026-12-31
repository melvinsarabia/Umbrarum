# Cargo dependency inventory

The Umbrarum 1.0.0 lockfile contains 234 external package versions.
This inventory uses the license fields reported by Cargo for those exact
versions. Legacy slash expressions are reproduced as declared. A manifest
field alone is insufficient to assemble third-party notices for a binary.

## How to read the graph

Cargo's locked metadata was compared with its all-target dependency trees.
Each library tree includes normal and build dependencies. Platform-specific
entries may be present even when building for a different operating system.
A consumer resolving a new lockfile can select different versions.

- **Both** (101) appears in both standalone library graphs.
- **HTTP** (50) and **Browser** (41) appear only in their respective standalone graphs.
- **Development** (15) appears when testing and example dependencies are included.
- **Lock only** (27) is resolved in the lockfile but absent from the trees above.

The HTTP-only graph contains neither a WebSocket transport nor process-wrap.
Neither library graph contains V8. External browsers and the optional
integration live outside this inventory. The benchmark driver separately
uses Python and psutil, which are supplied by the operator.

## Review notes

For source distribution Umbrarum includes its manifests and original code.
The registry packages are fetched separately by Cargo. When preparing a
binary distribution, inspect the resolved packages and the actual tools
and data included in that build.

- The brotli archive contains separate BSD and MIT notices. The matchit
  archive includes both its own license and the httprouter notice.
- The ring package includes license files for BoringSSL and other code in
  addition to its top-level license summary.
- Unicode data and ICU components include Unicode notices. The WebPKI root
  data package declares CDLA-Permissive-2.0.
- Treat `AND` expressions as cumulative when collecting notices. Preserve
  the original terms for selected alternatives and bundled subcomponents.
  The licenses of Umbrarum itself apply only to its original work.

## Reproduce the review

Use the release lockfile. The last command adds the development packages
to the combined library tree.

```sh
cargo metadata --locked --format-version 1
cargo tree --locked --target all --no-default-features --features http -e normal,build
cargo tree --locked --target all --no-default-features --features browser -e normal,build
cargo tree --locked --target all --all-features -e normal,build
cargo tree --locked --target all --all-features -e normal,build,dev
```

## Package declarations

| Crate | Version | Graph | Declared terms |
| --- | --- | --- | --- |
| [adler2](https://crates.io/crates/adler2/2.0.1) | 2.0.1 | HTTP | `0BSD OR MIT OR Apache-2.0` |
| [adler32furious](https://crates.io/crates/adler32furious/0.1.2) | 0.1.2 | Lock only | `MIT OR Apache-2.0` |
| [alloc-no-stdlib](https://crates.io/crates/alloc-no-stdlib/3.0.0) | 3.0.0 | HTTP | `BSD-3-Clause` |
| [alloc-stdlib](https://crates.io/crates/alloc-stdlib/0.3.0) | 0.3.0 | HTTP | `BSD-3-Clause` |
| [asn1-rs](https://crates.io/crates/asn1-rs/0.7.2) | 0.7.2 | Lock only | `MIT OR Apache-2.0` |
| [asn1-rs-derive](https://crates.io/crates/asn1-rs-derive/0.6.0) | 0.6.0 | Lock only | `MIT OR Apache-2.0` |
| [asn1-rs-impl](https://crates.io/crates/asn1-rs-impl/0.2.0) | 0.2.0 | Lock only | `MIT/Apache-2.0` |
| [async-compression](https://crates.io/crates/async-compression/0.4.56) | 0.4.56 | HTTP | `MIT OR Apache-2.0` |
| [atomic-waker](https://crates.io/crates/atomic-waker/1.1.2) | 1.1.2 | Both | `Apache-2.0 OR MIT` |
| [autocfg](https://crates.io/crates/autocfg/1.5.2) | 1.5.2 | Lock only | `Apache-2.0 OR MIT` |
| [axum](https://crates.io/crates/axum/0.8.9) | 0.8.9 | Development | `MIT` |
| [axum-core](https://crates.io/crates/axum-core/0.5.6) | 0.5.6 | Development | `MIT` |
| [base64](https://crates.io/crates/base64/0.22.1) | 0.22.1 | Both | `MIT OR Apache-2.0` |
| [base64](https://crates.io/crates/base64/0.23.1) | 0.23.1 | Both | `MIT OR Apache-2.0` |
| [bit-vec](https://crates.io/crates/bit-vec/0.9.1) | 0.9.1 | Lock only | `Apache-2.0 OR MIT` |
| [bitflags](https://crates.io/crates/bitflags/2.13.3) | 2.13.3 | Both | `MIT OR Apache-2.0` |
| [block-buffer](https://crates.io/crates/block-buffer/0.12.3) | 0.12.3 | Browser | `MIT OR Apache-2.0` |
| [brotli](https://crates.io/crates/brotli/9.1.6) | 9.1.6 | HTTP | `BSD-3-Clause AND MIT` |
| [brotli-decompressor](https://crates.io/crates/brotli-decompressor/6.4.2) | 6.4.2 | HTTP | `BSD-3-Clause/MIT` |
| [bumpalo](https://crates.io/crates/bumpalo/3.20.4) | 3.20.4 | Both | `MIT OR Apache-2.0` |
| [bytes](https://crates.io/crates/bytes/1.12.2) | 1.12.2 | Both | `MIT` |
| [cc](https://crates.io/crates/cc/1.16.0) | 1.16.0 | HTTP | `MIT OR Apache-2.0` |
| [cfg-if](https://crates.io/crates/cfg-if/1.0.5) | 1.0.5 | Both | `MIT OR Apache-2.0` |
| [cfg_aliases](https://crates.io/crates/cfg_aliases/0.2.2) | 0.2.2 | Browser | `MIT` |
| [chacha20](https://crates.io/crates/chacha20/0.10.2) | 0.10.2 | Browser | `MIT OR Apache-2.0` |
| [compression-codecs](https://crates.io/crates/compression-codecs/0.4.51) | 0.4.51 | HTTP | `MIT OR Apache-2.0` |
| [compression-core](https://crates.io/crates/compression-core/0.4.34) | 0.4.34 | HTTP | `MIT OR Apache-2.0` |
| [const-oid](https://crates.io/crates/const-oid/0.10.3) | 0.10.3 | Browser | `Apache-2.0 OR MIT` |
| [cookie](https://crates.io/crates/cookie/0.18.4) | 0.18.4 | HTTP | `MIT OR Apache-2.0` |
| [cpufeatures](https://crates.io/crates/cpufeatures/0.3.2) | 0.3.2 | Browser | `MIT OR Apache-2.0` |
| [crc32fast](https://crates.io/crates/crc32fast/1.5.6) | 1.5.6 | HTTP | `MIT OR Apache-2.0` |
| [crypto-common](https://crates.io/crates/crypto-common/0.2.2) | 0.2.2 | Browser | `MIT OR Apache-2.0` |
| [data-encoding](https://crates.io/crates/data-encoding/2.12.0) | 2.12.0 | Browser | `MIT` |
| [der-parser](https://crates.io/crates/der-parser/10.0.0) | 10.0.0 | Lock only | `MIT OR Apache-2.0` |
| [deranged](https://crates.io/crates/deranged/0.5.9) | 0.5.9 | HTTP | `MIT OR Apache-2.0` |
| [digest](https://crates.io/crates/digest/0.11.3) | 0.11.3 | Browser | `MIT OR Apache-2.0` |
| [displaydoc](https://crates.io/crates/displaydoc/0.2.7) | 0.2.7 | Both | `MIT OR Apache-2.0` |
| [equivalent](https://crates.io/crates/equivalent/1.0.3) | 1.0.3 | Both | `Apache-2.0 OR MIT` |
| [errno](https://crates.io/crates/errno/0.3.15) | 0.3.15 | Browser | `MIT OR Apache-2.0` |
| [fastrand](https://crates.io/crates/fastrand/2.5.0) | 2.5.0 | Browser | `Apache-2.0 OR MIT` |
| [find-msvc-tools](https://crates.io/crates/find-msvc-tools/0.1.18) | 0.1.18 | HTTP | `MIT OR Apache-2.0` |
| [flate2](https://crates.io/crates/flate2/1.2.0) | 1.2.0 | HTTP | `MIT OR Apache-2.0` |
| [fnv](https://crates.io/crates/fnv/1.0.7) | 1.0.7 | HTTP | `Apache-2.0 / MIT` |
| [form_urlencoded](https://crates.io/crates/form_urlencoded/1.2.3) | 1.2.3 | Both | `MIT OR Apache-2.0` |
| [futures](https://crates.io/crates/futures/0.3.34) | 0.3.34 | Browser | `MIT OR Apache-2.0` |
| [futures-channel](https://crates.io/crates/futures-channel/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [futures-core](https://crates.io/crates/futures-core/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [futures-executor](https://crates.io/crates/futures-executor/0.3.34) | 0.3.34 | Browser | `MIT OR Apache-2.0` |
| [futures-io](https://crates.io/crates/futures-io/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [futures-macro](https://crates.io/crates/futures-macro/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [futures-sink](https://crates.io/crates/futures-sink/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [futures-task](https://crates.io/crates/futures-task/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [futures-util](https://crates.io/crates/futures-util/0.3.34) | 0.3.34 | Both | `MIT OR Apache-2.0` |
| [getrandom](https://crates.io/crates/getrandom/0.2.17) | 0.2.17 | HTTP | `MIT OR Apache-2.0` |
| [getrandom](https://crates.io/crates/getrandom/0.4.4) | 0.4.4 | Browser | `MIT OR Apache-2.0` |
| [h2](https://crates.io/crates/h2/0.4.21) | 0.4.21 | HTTP | `MIT` |
| [hashbrown](https://crates.io/crates/hashbrown/0.17.2) | 0.17.2 | Both | `MIT OR Apache-2.0` |
| [http](https://crates.io/crates/http/1.6.0) | 1.6.0 | Both | `MIT OR Apache-2.0` |
| [http-body](https://crates.io/crates/http-body/1.1.0) | 1.1.0 | Both | `MIT` |
| [http-body-util](https://crates.io/crates/http-body-util/0.1.5) | 0.1.5 | Both | `MIT` |
| [httparse](https://crates.io/crates/httparse/1.10.1) | 1.10.1 | Both | `MIT OR Apache-2.0` |
| [httpdate](https://crates.io/crates/httpdate/1.0.4) | 1.0.4 | HTTP | `MIT OR Apache-2.0` |
| [hybrid-array](https://crates.io/crates/hybrid-array/0.4.16) | 0.4.16 | Browser | `MIT OR Apache-2.0` |
| [hyper](https://crates.io/crates/hyper/1.13.1) | 1.13.1 | Both | `MIT` |
| [hyper-rustls](https://crates.io/crates/hyper-rustls/0.27.11) | 0.27.11 | HTTP | `Apache-2.0 OR ISC OR MIT` |
| [hyper-util](https://crates.io/crates/hyper-util/0.1.23) | 0.1.23 | Both | `MIT` |
| [icu_collections](https://crates.io/crates/icu_collections/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [icu_locale_core](https://crates.io/crates/icu_locale_core/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [icu_normalizer](https://crates.io/crates/icu_normalizer/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [icu_normalizer_data](https://crates.io/crates/icu_normalizer_data/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [icu_properties](https://crates.io/crates/icu_properties/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [icu_properties_data](https://crates.io/crates/icu_properties_data/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [icu_provider](https://crates.io/crates/icu_provider/2.4.0) | 2.4.0 | Both | `Unicode-3.0` |
| [idna](https://crates.io/crates/idna/1.1.0) | 1.1.0 | Both | `MIT OR Apache-2.0` |
| [idna_adapter](https://crates.io/crates/idna_adapter/1.2.2) | 1.2.2 | Both | `Apache-2.0 OR MIT` |
| [indexmap](https://crates.io/crates/indexmap/2.15.0) | 2.15.0 | Both | `Apache-2.0 OR MIT` |
| [ipnet](https://crates.io/crates/ipnet/2.12.3) | 2.12.3 | Both | `MIT OR Apache-2.0` |
| [itoa](https://crates.io/crates/itoa/1.0.19) | 1.0.19 | Both | `MIT OR Apache-2.0` |
| [js-sys](https://crates.io/crates/js-sys/0.3.108) | 0.3.108 | Both | `MIT OR Apache-2.0` |
| [lazy_static](https://crates.io/crates/lazy_static/1.5.1) | 1.5.1 | Development | `MIT OR Apache-2.0` |
| [libc](https://crates.io/crates/libc/0.2.192) | 0.2.192 | Both | `MIT OR Apache-2.0` |
| [linux-raw-sys](https://crates.io/crates/linux-raw-sys/0.12.1) | 0.12.1 | Browser | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| [litemap](https://crates.io/crates/litemap/0.8.3) | 0.8.3 | Both | `Unicode-3.0` |
| [log](https://crates.io/crates/log/0.4.35) | 0.4.35 | Both | `MIT OR Apache-2.0` |
| [lru-slab](https://crates.io/crates/lru-slab/0.1.3) | 0.1.3 | Lock only | `MIT OR Apache-2.0 OR Zlib` |
| [matchit](https://crates.io/crates/matchit/0.8.4) | 0.8.4 | Development | `MIT AND BSD-3-Clause` |
| [memchr](https://crates.io/crates/memchr/2.8.4) | 2.8.4 | Both | `Unlicense OR MIT` |
| [mime](https://crates.io/crates/mime/0.3.18) | 0.3.18 | Development | `MIT OR Apache-2.0` |
| [minimal-lexical](https://crates.io/crates/minimal-lexical/0.2.1) | 0.2.1 | Lock only | `MIT/Apache-2.0` |
| [miniz_oxide](https://crates.io/crates/miniz_oxide/0.9.1) | 0.9.1 | HTTP | `MIT OR Zlib OR Apache-2.0` |
| [mio](https://crates.io/crates/mio/1.2.6) | 1.2.6 | Both | `MIT` |
| [nix](https://crates.io/crates/nix/0.32.0) | 0.32.0 | Browser | `MIT` |
| [nom](https://crates.io/crates/nom/7.1.3) | 7.1.3 | Lock only | `MIT` |
| [nu-ansi-term](https://crates.io/crates/nu-ansi-term/0.50.3) | 0.50.3 | Development | `MIT` |
| [num-bigint](https://crates.io/crates/num-bigint/0.4.8) | 0.4.8 | Lock only | `MIT OR Apache-2.0` |
| [num-conv](https://crates.io/crates/num-conv/0.2.2) | 0.2.2 | HTTP | `MIT OR Apache-2.0` |
| [num-integer](https://crates.io/crates/num-integer/0.1.47) | 0.1.47 | Lock only | `MIT OR Apache-2.0` |
| [num-traits](https://crates.io/crates/num-traits/0.2.19) | 0.2.19 | Lock only | `MIT OR Apache-2.0` |
| [oid-registry](https://crates.io/crates/oid-registry/0.8.1) | 0.8.1 | Lock only | `MIT OR Apache-2.0` |
| [once_cell](https://crates.io/crates/once_cell/1.21.4) | 1.21.4 | Both | `MIT OR Apache-2.0` |
| [pem](https://crates.io/crates/pem/4.0.1) | 4.0.1 | Development | `MIT` |
| [percent-encoding](https://crates.io/crates/percent-encoding/2.3.2) | 2.3.2 | Both | `MIT OR Apache-2.0` |
| [pin-project-lite](https://crates.io/crates/pin-project-lite/0.2.19) | 0.2.19 | Both | `Apache-2.0 OR MIT` |
| [potential_utf](https://crates.io/crates/potential_utf/0.1.6) | 0.1.6 | Both | `Unicode-3.0` |
| [powerfmt](https://crates.io/crates/powerfmt/0.2.1) | 0.2.1 | HTTP | `MIT OR Apache-2.0` |
| [proc-macro2](https://crates.io/crates/proc-macro2/1.0.113) | 1.0.113 | Both | `MIT OR Apache-2.0` |
| [process-wrap](https://crates.io/crates/process-wrap/11.1.0) | 11.1.0 | Browser | `Apache-2.0 OR MIT` |
| [psl](https://crates.io/crates/psl/2.1.284) | 2.1.284 | HTTP | `MIT/Apache-2.0` |
| [psl-types](https://crates.io/crates/psl-types/2.0.11) | 2.0.11 | HTTP | `MIT/Apache-2.0` |
| [quinn](https://crates.io/crates/quinn/0.11.12) | 0.11.12 | Lock only | `MIT OR Apache-2.0` |
| [quinn-proto](https://crates.io/crates/quinn-proto/0.11.19) | 0.11.19 | Lock only | `MIT OR Apache-2.0` |
| [quinn-udp](https://crates.io/crates/quinn-udp/0.5.16) | 0.5.16 | Lock only | `MIT OR Apache-2.0` |
| [quote](https://crates.io/crates/quote/1.0.47) | 1.0.47 | Both | `MIT OR Apache-2.0` |
| [r-efi](https://crates.io/crates/r-efi/7.2.0) | 7.2.0 | Browser | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| [rand](https://crates.io/crates/rand/0.10.5) | 0.10.5 | Browser | `MIT OR Apache-2.0` |
| [rand_core](https://crates.io/crates/rand_core/0.10.1) | 0.10.1 | Browser | `MIT OR Apache-2.0` |
| [rand_pcg](https://crates.io/crates/rand_pcg/0.10.3) | 0.10.3 | Lock only | `MIT OR Apache-2.0` |
| [rcgen](https://crates.io/crates/rcgen/0.14.12) | 0.14.12 | Development | `MIT OR Apache-2.0` |
| [reqwest](https://crates.io/crates/reqwest/0.12.28) | 0.12.28 | Both | `MIT OR Apache-2.0` |
| [ring](https://crates.io/crates/ring/0.17.14) | 0.17.14 | HTTP | `Apache-2.0 AND ISC` |
| [rustc-hash](https://crates.io/crates/rustc-hash/2.1.5) | 2.1.5 | Lock only | `Apache-2.0 OR MIT` |
| [rusticata-macros](https://crates.io/crates/rusticata-macros/4.1.0) | 4.1.0 | Lock only | `MIT/Apache-2.0` |
| [rustix](https://crates.io/crates/rustix/1.1.7) | 1.1.7 | Browser | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| [rustls](https://crates.io/crates/rustls/0.23.49) | 0.23.49 | HTTP | `Apache-2.0 OR ISC OR MIT` |
| [rustls-pki-types](https://crates.io/crates/rustls-pki-types/1.16.0) | 1.16.0 | HTTP | `MIT OR Apache-2.0` |
| [rustls-webpki](https://crates.io/crates/rustls-webpki/0.103.17) | 0.103.17 | HTTP | `ISC` |
| [rustversion](https://crates.io/crates/rustversion/1.0.23) | 1.0.23 | Both | `MIT OR Apache-2.0` |
| [ryu](https://crates.io/crates/ryu/1.0.23) | 1.0.23 | Both | `Apache-2.0 OR BSL-1.0` |
| [serde](https://crates.io/crates/serde/1.0.230) | 1.0.230 | Both | `MIT OR Apache-2.0` |
| [serde_core](https://crates.io/crates/serde_core/1.0.230) | 1.0.230 | Both | `MIT OR Apache-2.0` |
| [serde_derive](https://crates.io/crates/serde_derive/1.0.230) | 1.0.230 | Both | `MIT OR Apache-2.0` |
| [serde_json](https://crates.io/crates/serde_json/1.0.157) | 1.0.157 | Both | `MIT OR Apache-2.0` |
| [serde_path_to_error](https://crates.io/crates/serde_path_to_error/0.1.20) | 0.1.20 | Development | `MIT OR Apache-2.0` |
| [serde_urlencoded](https://crates.io/crates/serde_urlencoded/0.7.1) | 0.7.1 | Both | `MIT/Apache-2.0` |
| [sha1](https://crates.io/crates/sha1/0.11.0) | 0.11.0 | Browser | `MIT OR Apache-2.0` |
| [sharded-slab](https://crates.io/crates/sharded-slab/0.1.7) | 0.1.7 | Development | `MIT` |
| [shlex](https://crates.io/crates/shlex/2.0.1) | 2.0.1 | HTTP | `MIT OR Apache-2.0` |
| [signal-hook-registry](https://crates.io/crates/signal-hook-registry/1.4.9) | 1.4.9 | Browser | `MIT OR Apache-2.0` |
| [simd-adler32](https://crates.io/crates/simd-adler32/0.3.10) | 0.3.10 | HTTP | `MIT` |
| [sirocco](https://crates.io/crates/sirocco/0.4.3) | 0.4.3 | Lock only | `MIT OR Apache-2.0` |
| [slab](https://crates.io/crates/slab/0.4.12) | 0.4.12 | Both | `MIT` |
| [smallvec](https://crates.io/crates/smallvec/1.16.7) | 1.16.7 | Both | `MIT OR Apache-2.0` |
| [socket2](https://crates.io/crates/socket2/0.6.7) | 0.6.7 | Both | `MIT OR Apache-2.0` |
| [stable_deref_trait](https://crates.io/crates/stable_deref_trait/1.2.1) | 1.2.1 | Both | `MIT OR Apache-2.0` |
| [subtle](https://crates.io/crates/subtle/2.6.1) | 2.6.1 | HTTP | `BSD-3-Clause` |
| [syn](https://crates.io/crates/syn/2.0.119) | 2.0.119 | Browser | `MIT OR Apache-2.0` |
| [syn](https://crates.io/crates/syn/3.0.12) | 3.0.12 | Both | `MIT OR Apache-2.0` |
| [sync_wrapper](https://crates.io/crates/sync_wrapper/1.0.3) | 1.0.3 | Both | `Apache-2.0` |
| [synstructure](https://crates.io/crates/synstructure/0.13.2) | 0.13.2 | Lock only | `MIT` |
| [synstructure](https://crates.io/crates/synstructure/0.14.0) | 0.14.0 | Both | `MIT` |
| [tempfile](https://crates.io/crates/tempfile/3.27.0) | 3.27.0 | Browser | `MIT OR Apache-2.0` |
| [thiserror](https://crates.io/crates/thiserror/2.0.27) | 2.0.27 | Both | `MIT OR Apache-2.0` |
| [thiserror-impl](https://crates.io/crates/thiserror-impl/2.0.27) | 2.0.27 | Both | `MIT OR Apache-2.0` |
| [thread_local](https://crates.io/crates/thread_local/1.1.10) | 1.1.10 | Development | `MIT OR Apache-2.0` |
| [time](https://crates.io/crates/time/0.3.55) | 0.3.55 | HTTP | `MIT OR Apache-2.0` |
| [time-core](https://crates.io/crates/time-core/0.1.9) | 0.1.9 | HTTP | `MIT OR Apache-2.0` |
| [time-macros](https://crates.io/crates/time-macros/0.2.32) | 0.2.32 | HTTP | `MIT OR Apache-2.0` |
| [tinystr](https://crates.io/crates/tinystr/0.8.5) | 0.8.5 | Both | `Unicode-3.0` |
| [tinyvec](https://crates.io/crates/tinyvec/1.13.3) | 1.13.3 | Lock only | `Zlib OR Apache-2.0 OR MIT` |
| [tokio](https://crates.io/crates/tokio/1.55.1) | 1.55.1 | Both | `MIT` |
| [tokio-macros](https://crates.io/crates/tokio-macros/2.7.2) | 2.7.2 | Both | `MIT` |
| [tokio-rustls](https://crates.io/crates/tokio-rustls/0.26.6) | 0.26.6 | HTTP | `MIT OR Apache-2.0` |
| [tokio-stream](https://crates.io/crates/tokio-stream/0.1.19) | 0.1.19 | Development | `MIT` |
| [tokio-tungstenite](https://crates.io/crates/tokio-tungstenite/0.30.0) | 0.30.0 | Browser | `MIT` |
| [tokio-util](https://crates.io/crates/tokio-util/0.7.20) | 0.7.20 | Both | `MIT` |
| [tower](https://crates.io/crates/tower/0.5.3) | 0.5.3 | Both | `MIT` |
| [tower-http](https://crates.io/crates/tower-http/0.6.11) | 0.6.11 | Both | `MIT` |
| [tower-layer](https://crates.io/crates/tower-layer/0.3.3) | 0.3.3 | Both | `MIT` |
| [tower-service](https://crates.io/crates/tower-service/0.3.3) | 0.3.3 | Both | `MIT` |
| [tracing](https://crates.io/crates/tracing/0.1.45) | 0.1.45 | Both | `MIT` |
| [tracing-attributes](https://crates.io/crates/tracing-attributes/0.1.32) | 0.1.32 | Both | `MIT` |
| [tracing-core](https://crates.io/crates/tracing-core/0.1.37) | 0.1.37 | Both | `MIT` |
| [tracing-log](https://crates.io/crates/tracing-log/0.2.0) | 0.2.0 | Development | `MIT` |
| [tracing-subscriber](https://crates.io/crates/tracing-subscriber/0.3.24) | 0.3.24 | Development | `MIT` |
| [try-lock](https://crates.io/crates/try-lock/0.2.5) | 0.2.5 | Both | `MIT` |
| [tungstenite](https://crates.io/crates/tungstenite/0.30.0) | 0.30.0 | Browser | `MIT OR Apache-2.0` |
| [typenum](https://crates.io/crates/typenum/1.20.1) | 1.20.1 | Browser | `MIT OR Apache-2.0` |
| [unicode-ident](https://crates.io/crates/unicode-ident/1.0.27) | 1.0.27 | Both | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| [untrusted](https://crates.io/crates/untrusted/0.9.0) | 0.9.0 | HTTP | `ISC` |
| [url](https://crates.io/crates/url/2.5.9) | 2.5.9 | Both | `MIT OR Apache-2.0` |
| [utf8_iter](https://crates.io/crates/utf8_iter/1.1.0) | 1.1.0 | Both | `Apache-2.0 OR MIT` |
| [utf_types](https://crates.io/crates/utf_types/1.0.0) | 1.0.0 | Both | `Apache-2.0 OR MIT` |
| [valuable](https://crates.io/crates/valuable/0.1.1) | 0.1.1 | Lock only | `MIT` |
| [version_check](https://crates.io/crates/version_check/0.9.5) | 0.9.5 | HTTP | `MIT/Apache-2.0` |
| [want](https://crates.io/crates/want/0.3.2) | 0.3.2 | Both | `MIT` |
| [wasi](https://crates.io/crates/wasi/0.11.1+wasi-snapshot-preview1) | 0.11.1+wasi-snapshot-preview1 | Both | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| [wasm-bindgen](https://crates.io/crates/wasm-bindgen/0.2.131) | 0.2.131 | Both | `MIT OR Apache-2.0` |
| [wasm-bindgen-futures](https://crates.io/crates/wasm-bindgen-futures/0.4.81) | 0.4.81 | Both | `MIT OR Apache-2.0` |
| [wasm-bindgen-macro](https://crates.io/crates/wasm-bindgen-macro/0.2.131) | 0.2.131 | Both | `MIT OR Apache-2.0` |
| [wasm-bindgen-macro-support](https://crates.io/crates/wasm-bindgen-macro-support/0.2.131) | 0.2.131 | Both | `MIT OR Apache-2.0` |
| [wasm-bindgen-shared](https://crates.io/crates/wasm-bindgen-shared/0.2.131) | 0.2.131 | Both | `MIT OR Apache-2.0` |
| [wasm-streams](https://crates.io/crates/wasm-streams/0.4.2) | 0.4.2 | HTTP | `MIT OR Apache-2.0` |
| [web-sys](https://crates.io/crates/web-sys/0.3.108) | 0.3.108 | Both | `MIT OR Apache-2.0` |
| [web-time](https://crates.io/crates/web-time/1.1.0) | 1.1.0 | Lock only | `MIT OR Apache-2.0` |
| [webpki-roots](https://crates.io/crates/webpki-roots/1.0.12) | 1.0.12 | HTTP | `CDLA-Permissive-2.0` |
| [windows](https://crates.io/crates/windows/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-collections](https://crates.io/crates/windows-collections/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-core](https://crates.io/crates/windows-core/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-future](https://crates.io/crates/windows-future/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-implement](https://crates.io/crates/windows-implement/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-interface](https://crates.io/crates/windows-interface/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-link](https://crates.io/crates/windows-link/0.101.0) | 0.101.0 | Both | `MIT OR Apache-2.0` |
| [windows-link](https://crates.io/crates/windows-link/0.2.1) | 0.2.1 | Both | `MIT OR Apache-2.0` |
| [windows-numerics](https://crates.io/crates/windows-numerics/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-reference](https://crates.io/crates/windows-reference/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-result](https://crates.io/crates/windows-result/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-strings](https://crates.io/crates/windows-strings/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-sys](https://crates.io/crates/windows-sys/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-sys](https://crates.io/crates/windows-sys/0.52.0) | 0.52.0 | HTTP | `MIT OR Apache-2.0` |
| [windows-sys](https://crates.io/crates/windows-sys/0.61.2) | 0.61.2 | Both | `MIT OR Apache-2.0` |
| [windows-targets](https://crates.io/crates/windows-targets/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows-threading](https://crates.io/crates/windows-threading/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows-time](https://crates.io/crates/windows-time/0.101.0) | 0.101.0 | Browser | `MIT OR Apache-2.0` |
| [windows_aarch64_gnullvm](https://crates.io/crates/windows_aarch64_gnullvm/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_aarch64_msvc](https://crates.io/crates/windows_aarch64_msvc/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_i686_gnu](https://crates.io/crates/windows_i686_gnu/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_i686_gnullvm](https://crates.io/crates/windows_i686_gnullvm/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_i686_msvc](https://crates.io/crates/windows_i686_msvc/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_x86_64_gnu](https://crates.io/crates/windows_x86_64_gnu/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_x86_64_gnullvm](https://crates.io/crates/windows_x86_64_gnullvm/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [windows_x86_64_msvc](https://crates.io/crates/windows_x86_64_msvc/0.52.6) | 0.52.6 | HTTP | `MIT OR Apache-2.0` |
| [writeable](https://crates.io/crates/writeable/0.6.4) | 0.6.4 | Both | `Unicode-3.0` |
| [x509-parser](https://crates.io/crates/x509-parser/0.18.1) | 0.18.1 | Lock only | `MIT OR Apache-2.0` |
| [yasna](https://crates.io/crates/yasna/0.6.0) | 0.6.0 | Development | `MIT OR Apache-2.0` |
| [yoke](https://crates.io/crates/yoke/0.8.4) | 0.8.4 | Both | `Unicode-3.0` |
| [yoke-derive](https://crates.io/crates/yoke-derive/0.8.4) | 0.8.4 | Both | `Unicode-3.0` |
| [zerofrom](https://crates.io/crates/zerofrom/0.1.8) | 0.1.8 | Both | `Unicode-3.0` |
| [zerofrom-derive](https://crates.io/crates/zerofrom-derive/0.1.8) | 0.1.8 | Both | `Unicode-3.0` |
| [zeroize](https://crates.io/crates/zeroize/1.9.2) | 1.9.2 | HTTP | `Apache-2.0 OR MIT` |
| [zerotrie](https://crates.io/crates/zerotrie/0.2.5) | 0.2.5 | Both | `Unicode-3.0` |
| [zerovec](https://crates.io/crates/zerovec/0.11.9) | 0.11.9 | Both | `Unicode-3.0` |
| [zerovec-derive](https://crates.io/crates/zerovec-derive/0.11.7) | 0.11.7 | Both | `Unicode-3.0` |
| [zlib-rs](https://crates.io/crates/zlib-rs/0.6.10) | 0.6.10 | Lock only | `Zlib` |
| [zmij](https://crates.io/crates/zmij/1.0.23) | 1.0.23 | Both | `MIT` |
