# Driving the real window

`run.mjs` builds the app, starts it in its real window with a small made-up
Steam folder, and uses it as a person would: it picks maps, generates, cancels,
opens native dialogs, closes the window. It runs on Linux only.

It needs WebKit's WebDriver (`webkit2gtk-driver`), `xvfb`, ImageMagick, Python 3
with `libX11` and `libXtst`, and `cargo install tauri-driver`. There are no
packages to install here. From the root of the repository, after `npm --prefix ui ci`:

    xvfb-run -a -s "-screen 0 1280x800x24" node e2e/run.mjs

`--no-build` uses what was built last. With `scripts/fetch-reference.sh` run
before, it also uses the real map `dm_lockdown`. Pictures of the window go to
`e2e/out`. `E2E_PORT` changes the port of tauri-driver (4444, and the next one).
