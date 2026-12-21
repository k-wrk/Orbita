# Workers: supervision, restarts and shutdown

With `workers = N` (or `ORBITA_WORKERS=N`, or `"auto"`) and `N > 1`, `http.serve` runs a small **parent** process and
N **worker** processes. Each worker is the same `ob` binary, started with `ORBITA_WORKER_ID=1..N`, and they all listen
on one port through `SO_REUSEPORT`. The parent does not serve requests: it keeps the workers alive and stops them.

## When a worker dies

The parent notices at once and starts a replacement **with the same `ORBITA_WORKER_ID`**. It logs the pid, the id,
how the worker ended (an exit code, or the signal that killed it) and how long it had been running:

```text
ob: worker #2 (pid 4121) exited with signal 9 after 312.4s
ob: worker #2 restarted (pid 4377)
```

This covers a worker killed for memory, one that panicked, and one that left on its own because it reached
`max_requests`. The other workers keep serving while the replacement starts.

### Pauses and the limit

| Event | Behavior |
| :--- | :--- |
| **Clean exit** (code 0, for example `max_requests`) | Restarts at once and counts for nothing. |
| **Crash** | The first restart waits 200 ms, and the wait doubles each time the worker crashes again, up to 5 s. |
| **Limit** | 5 crashes of one id inside 10 s and the parent **stops restarting that id**, logs an error, and leaves the others running. |
| **A long run** | A worker that ran 30 s or more before dying starts again from a clean slate. |

```text
ob: ERROR worker #2 died 5 times within 10s: not restarting it. The other workers keep serving; fix the cause and restart the server to bring it back.
```

If every id is given up on, the parent has nothing left to run and exits with an error.

| Variable | Default | Meaning |
| :--- | :--- | :--- |
| `ORBITA_WORKER_RESTART_LIMIT` | `5` | Crashes of one id inside the window that stop its restarts. |
| `ORBITA_WORKER_RESTART_WINDOW` | `10` | The window, in seconds. |
| `ORBITA_WORKER_BACKOFF_MS` | `200` | The first pause before a restart after a crash, in milliseconds. |

## `max_requests`

A worker with `max_requests = N` serves N requests and leaves with code 0; the parent starts a new one at once, so
the cluster keeps its size. Each worker's limit is spread by about ±10%, so the workers do not all recycle at the
same moment.

## Stopping

`SIGINT` or `SIGTERM` on the parent asks **every worker at the same time** to finish the requests it has (`SIGTERM`),
and waits for all of them under **one deadline**, 8 seconds by default. Whatever still runs when it passes is killed.
Set it with `ORBITA_SHUTDOWN_TIMEOUT` (seconds).

## Channels across workers

`ob:broadcast` keeps its subscribers in the memory of each worker. To make a message reach all of them, the parent runs a
small relay on the loopback interface: a worker that uses `ob:broadcast` connects to it, sends what it publishes, and
delivers what the others publish. Messages keep the order they were published in. The parent also holds the presence
lists: a worker that starts later is told who is present, and when a worker dies its members leave and the others see
`presence.left`.

The connection is protected by a token that the parent puts in the environment of its workers
(`ORBITA_RELAY`, `ORBITA_RELAY_TOKEN`); a process that does not have it is ignored. A server with `workers = 1` has no
parent and no relay, and a worker started by hand does not connect. The relay covers the workers of one machine.

## Threads per worker

Each worker runs the async runtime on its share of the CPUs: the CPUs the process may use divided by the number of workers, at least one. `TOKIO_WORKER_THREADS`, when set, is passed to the workers unchanged.

## If the parent is killed

A worker stops when its parent is gone, so a parent killed with `SIGKILL` does not leave workers holding the port.
On Linux the kernel signals the worker; on every Unix the worker also checks its parent once a second. On Windows
workers are not tied to the parent: stop them with the parent (`taskkill /T`).

## A handler stuck in a loop

`HANDLER_TIMEOUT` (60 s) only fires when a handler awaits something. A Lua handler in a loop that never awaits holds
the worker's whole VM, and no timer can stop it. Set `ORBITA_HANDLER_TIME_LIMIT=<seconds>` and the VM stops any code
that has run that long without handing control back: the request answers `504`, and the worker serves the next one.
It is **off by default**, because the check runs inside the interpreter at every function call and loop turn.
It looks at how long the code ran without yielding, not at how long the request took, so a handler that waits on
the database for a minute is not affected. It takes the VM's interrupt, which the queue worker also uses: do not
combine it with a queue worker in the same process.
