# EasyMesh

EasyMesh is a Rust library and command-line tool that turns Source engine `.bsp` maps into Garry's Mod `.nav` files without running the game. It is in early development: run the command-line tool with `cargo run -p easymesh-cli`, which for now only prints its version. The generation method follows Valve's published navigation mesh generator from the Source SDK 2013; no SDK code is included in this repository (`scripts/fetch-reference.sh` downloads a local, git-ignored copy for development reference).
