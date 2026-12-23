# Crates.io release checks

| Cargo package | Executables |
| --- | --- |
| `elizabeth-anne-alexander` | `elizabeth-anne-alexander` |
| `monthly-close-control-plane` | `close-control` |
| `review-ready-gate` | `review-ready` |
| `xero-trial-balance-export` | `export-tb` and `xero-tb-auth` |

1. On the reviewed release commit, run the component's documented checks. Get
   the owner's approval for the package name, version and commit before tagging
   or publishing. Confirm the component's signed `<package>/vX.Y.Z` tag points
   to the approved commit.
2. From the component directory, inspect the package using
   `cargo package --locked --list` and build it with `cargo package --locked`.
   Check the licence, attribution notice and required runtime data. For
   `xero-trial-balance-export`, verify that `data/cacert.pem` matches the
   digest in `NOTICE` and the source package contains `data/certifi-LICENSE`.
   crates.io refuses a package over 10 MB; `cargo package` prints the size.
3. Install from the unpacked source archive with `cargo install --locked --path .`.
   Follow the component's fabricated example instructions or run both exporter
   commands' `--help` option in an empty directory.
4. After publication, verify the registry entry and install the exact release
   with `cargo install --locked <package> --version <X.Y.Z>`.
