# BYOLD / NightmareCatcher

somehow not the literal worst BYOND client reimplementation ever

## How do I use it?

- Ideally be building on Linux, as the script was made and tested on that platform. No promises on support for other OSes.
- Somehow aquire a copy of the `wire` folder. The repo needs that for both the hub and NC itself. :P
- Run `git lfs pull` to download the CEF libraries needed for compilation.
- Ensure Rust/Cargo are installed as well as Python 3.11 or newer.
- Run `python3 installer/build.py <buildID>` with whatever build ID you want. Don't look at the buildscript. That thing is a horrifying mess.

The following flags are supported by the buildscript:
- `--sysroot`: Linux only; builds against a specified sysroot (useful if you want lower glibc compat)
- `--no-default-features`: Disables the default feature-set so the ones defined in `--features/--hub-features` are the only flags.
- `--features <comma seperated list>`: Specifies specific feature-flags for building NC. The main four flags are `rc2`, `debug` and `tracy`. An example list would be `rc2,tracy`.
- `--hub-features <comma seperated list>`: --features but for the hub, same format there.
- `--nottester`: Adds the `nottester` flag and pre-sets a 1 month calendar expiry. **You cannot use this flag while compiling for Windows. You already have BYOND, go sit down and wait.**
- `--target <os>`: Targets a specific OS. Supports cross-compilation. The currently supported OSes are `linux`, `windows` and `macos`. **This will compile a different Adderall package format for each OS.**
- `--install`: Immediately runs and installs the packaged build without outputting to dist/.
- `--keep-old`: When used with `--install`, doesn't wipe your old builds after installation. Equivalent to not checking that box in the installer.

There are probably others that I forgot I added and didn't write.

- Check dist/ for the compiled Adderall binary once you're done.

# Licensing

All changes at this time are licensed under All Rights Reserved. 

# AI Usage Disclosure

A major part of this project was done with the assistance of LLMs (OpenAI/Anthropic models), particularly a large amount of the coding and reverse engineering work.

All design decisions and language was human-written. Rendering code (/client/renderer/) was made by Absolucy with edits by the project to fix issues.

All of this is to say **don't trust a single line of code in this repository** as of yet, it is a mess of my own architecture and theirs and I would rather not leave it in the state it is in.
