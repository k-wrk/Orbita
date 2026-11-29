# REPL, Eval & Watch Mode

`ob` includes built-in developer tools to speed up iteration without external utilities.

## `ob eval`

Evaluate a Lua or TypeLua snippet directly from the command line:

```bash
ob eval 'local x: number = 21; print(x * 2)'
```

Supports all permission flags (`--allow-read`, `--allow-net`, `-A`, etc.):

```bash
ob eval --allow-read=ob.toml 'print(require("ob:fs").read_file("ob.toml"))'
```

## `ob repl`

Start an interactive Luau / TypeLua console. Simple expressions are automatically evaluated and printed:

```bash
ob repl
```

```text
Orbita v0.1.0 (Luau / TypeLua REPL)

ob> 2 + 2
4
ob> require("ob:json").encode({ runtime = "Orbita" })
"{\"runtime\":\"Orbita\"}"
ob> .exit
```

## `ob run --watch`

Watches `.lua`, `.tyl`, `.luax`, `.tylx`, and `ob.toml` files in your project and automatically restarts execution whenever a file changes:

```bash
ob run src/main.tyl --watch
```

Combine with permission flags as needed:

```bash
ob run --watch --allow-net=127.0.0.1:3000 src/server.luax
```
