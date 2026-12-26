# 026 · Packages

**Status:** accepted (2026-12-26).

## Context

Code written for one game should be usable in another: `tern add <git-url>` puts it in the project's
`packages/` folder, `tern remove` takes it out, and each is locked to a git commit. A package is code from a
stranger, fetched with a program (git) that can run a great deal on its own, into a project that may have
permissions. There is no registry of packages, and none is planned here.

## Decision

### What a package is

A git repository with two files at its top:

```toml
# tern-package.toml
[package]
name = "particles"
version = "1.0"                       # optional, shown when it is added
description = "Sparks and smoke"      # optional, shown when it is added
```

and `__init__.tern`: the repository is the Tern package (LANGUAGE.md §9). Its modules import each other with
relative imports (`from . import maths`), since an absolute `import maths` would find the project's `maths`.
Other keys and tables of `tern-package.toml` mean nothing. A package brings no packages of its own: what it
needs, the project adds, so that every address that code comes from is one that the user typed or that
`tern.lock` shows.

A name is 1 to 64 small letters, digits and `_`, starting with a letter. It is not a word of the language, a
module of the standard library, `te`, `tern`, `builtins`, `native`, `packages` or a device name of Windows.
Small letters only, so that two names are never one folder on Windows or macOS.

### Where it goes, and how it is imported

In `packages/NAME/` of the project, which is the folder with `tern.toml`. A project with a `tern.toml` is
required. `import NAME` finds it, and the order of `import` is now:

script folder → project root → standard library → native modules (`te`) → `packages/`

`packages/` came before the standard library; it is now last, so that nothing put there can take the place of
`json`, of `te`, or of a module of the project. `tern add` refuses a name that a module of the project root or
of the main script's folder has, or that something in `packages/` that it did not put there has. `tern check`
and the language server look modules up in the same order.

### The commands

- `tern add URL` fetches what the repository offers, or the tag, branch or commit of `--ref`, writes the
  package and records it. Adding a name again from the same address updates it; from another address it is
  refused.
- `tern add` alone fetches what `tern.lock` lists and is not in `packages/`, at the locked commit.
- `tern remove NAME` deletes a package that `tern add` put there, and its entry. Not one that was changed:
  nothing is removed then, so that no work is lost.

`tern add` prints where the package comes from, the commit, the files (the first 60), what was left out, and
what the code of the project may do, which is what the package may do. It asks no question: the user named the
address, and nothing runs until the program does.

### The lock file

`tern.lock`, at the top of the project, to be kept with it:

```toml
version = 1

[[package]]
name = "particles"
url = "https://example.com/particles.git"
ref = "v1.0"            # if a tag or a branch was asked for
commit = "…40 hex…"
sha256 = "…64 hex…"
```

`sha256` is of the files as written: the SHA-256 of one line `<sha256 of the file>  <path>` for each file,
ordered by path. Hidden files, `Thumbs.db` and `desktop.ini` do not count; a link in the folder is never
right, nor a name with a line end or another character that is not seen. It needs no git to check.

`tern run`, `tern repl` and `tern build` check every listed package before they start, and refuse when one is
missing or is not what was added. Nothing is written over a folder that was changed: delete it to fetch it
again, or take its entry out of `tern.lock` to make it the project's own code. `packages/.gitattributes`
tells git to keep the files byte for byte in a project that is kept in git.

A lock that came with someone else's project is held to the same rules as what a user types. `tern add` alone
then connects to the addresses in it, which it prints, and writes nothing whose digest is not the locked one.

The digest guards against files that changed by accident or behind the user's back. It is no signature:
whoever can write the project can write the lock too.

### Nothing runs when a package is added

`tern add` writes files. It runs no code of the package: there are no install scripts. Git is kept from
running anything of the repository or of its address:

- **Addresses**: only `https://host/path`, `ssh://[user@]host/path` and `user@host:path`, of a small set of
  characters. No `file://`, path of this computer, `ext::` or other `transport::address`, `http://` or
  `git://`, nothing that starts with `-` (nor a host or user that does), no user or password in an `https`
  address (it would be written in `tern.lock`). `--ref` is a plain name or a whole commit id. Git also gets
  `GIT_ALLOW_PROTOCOL=https:ssh`, which holds for redirects, and `--` before the address.
- **No working tree**: git fetches into an empty bare repository made for the one command in the temporary
  folder, with an empty template. Files are read one by one with `git cat-file`, so no checkout, filter,
  attribute, line-end conversion or submodule applies.
- **Configuration**: hooks are pointed at an empty folder, the file monitor and automatic maintenance are
  off, objects are checked (`transfer.fsckObjects`), and variables such as `GIT_DIR` are removed.
- **Nothing is asked**: no prompt of git, of ssh (a key with a passphrase needs ssh-agent, and a new host
  must be known to ssh already) or of a password manager.

What the user configured for the network still applies (proxies, certificates, `url.insteadOf`, ssh
settings, stored passwords): it is the user's own, and private repositories need it. `git` is looked for only
in the absolute folders of `PATH`, so a `git` lying in a downloaded project is not run.

### What a commit may hold

The whole package is refused, and nothing written, for: a symbolic link; a submodule; a name with `.` or
`..`, a backslash, a colon or another character or device name that Windows does not allow, one ending in a dot
or space, one with characters that are not seen; a `.git` (or `git~1`) anywhere; two names that differ at most
in capital letters; more than 30 folders deep, more than 2000 files, a file over 16 MB or more than 64 MB in
all; more than 128 MB to download; or a commit, tree or file of more than 128 MB to read, which is what git
may load in one piece (`GIT_ALLOC_LIMIT`, with one thread and a small cache: it bounds each piece that git
holds, not their sum, which the system does not let `tern` limit in the same way everywhere). A tree made to expand without end is stopped by these counts and by
time limits, and git is ended with the programs it started. Ctrl+C ends it so, and on Unix SIGTERM, SIGHUP
(a closed terminal) and SIGQUIT do too, and the temporary folder is removed; SIGKILL leaves both behind.

Left out, and said: hidden files and folders, and any `tern.toml` or `tern.lock`.

### Permissions

A package has no permissions of its own and cannot add to the project's: it cannot bring a `tern.toml`, and
nothing of `tern-package.toml` grants anything. **Its code runs with everything the project has**: the `files`
of `tern.toml`, `--allow`, what the user has answered "always" to for this project, its `network` and
`local_network` (ADR 015), and it can make the program ask for more, as the project's own code can. There is
no sandbox between a package and the rest of the program: it can read and change the program's objects and
modules. Add only packages you trust.

Which `tern.toml` limits a script goes by where the script really is, and never looks up to the home folder
(`import` goes by the path as it was named). Where the two lead to different projects, and the one that
`import` takes `packages/` from has packages, `tern run` refuses to start: the script would import them with no
limit, or with the permissions of another project. That is a script reached through a link that leads out of
the project, or one in a folder of a project that is the home folder.

`tern repl` is not limited in any way, in a project or out of one (it has no permissions to check against and
no `te`): what is typed there, and a package imported there, reaches whatever the user can, `tern.toml`,
`tern.lock` and `packages/` included. It checks the packages of its project before it starts, as `tern run`
does, and says this when there are some.

So that a package cannot give itself more for the next run, or stay after `tern remove`, a project with a
`tern.lock` does not let its running program write into its `packages/`, nor write a `tern.toml`, a
`tern.lock` or anything of a `.git` anywhere in it, whatever `files` lists. (A `tern.toml` next to a script
makes that folder the script's project, with what it declares.) Where one of them is a link, what it leads to
is kept too.

A program that may write above its project (`--allow`, or a yes to a folder there) could get the same by way
of a folder: move the project away, change it and move it back, or prepare a folder and move it in. So the
program of such a project also does not move or remove its project folder or one above it, nor a folder that
holds a `tern.toml`, `tern.lock` or `.git` (or a `permissions.toml`) at any depth, wherever the folder is.
`os.makedirs(..., exist_ok=True)` on them still works. No program whose files are limited, with packages or
without, moves or removes a folder that holds the file of the remembered answers.

These rules are about what says what a project may do and what it runs. They do not make a program that may
write outside its project harmless: with `--allow` over your home folder, a package can write the files that
your shell or your system runs.

### Builds, offline, and without git

`tern build` checks the lock, and packs `packages/` and `tern.lock` with the rest of the project; a built game
imports its packages from inside itself. What a build leaves out by itself in a project (a `venv` or
`node_modules` folder, `.pyc` files, what looks like a private key, ADR 025) it does not leave out of an
installed package, whose files are the ones the lock names: only hidden files, and what `exclude` or
`--exclude` say. Only `tern add` uses the network or git. Running, checking, building
and removing work offline and without git installed. Without git, `tern add` says where to get it (a `tern
add` that has nothing to fetch works without it).

## Consequences

- A module of one's own that was in `packages/` and had the name of a standard module no longer takes its
  place.
- A program with `files = ["."]` can still change the project's own scripts, or anything else in the folder,
  and what it changed stays. `tern remove` undoes only the package. In a project without packages nothing
  changes: its program can write its `tern.toml` if `files` allows it.
- `tern fmt` and `tern check` given a folder leave installed packages alone; a file or package named on the
  command line is included. An editor that formats a package's file on save changes it, and the next run says
  so.
- Reload on save applies a change of a package's file to a running game as any other; the next start refuses
  it.
- A package that depends on another says so in its own words only.
- Two `tern add` at once on one project are not guarded against.
- A package loads no native plugin of its own, and the project's only as the project's code does
  ([ADR 027](027-native-plugins.md)).
