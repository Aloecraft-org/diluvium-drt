# 39-slow-work-in-a-worker

A server that stays quick while one request is slow. `GET /slow` takes a
second; requests that arrive during that second are answered at once.

## Run it

```
cd examples/39-slow-work-in-a-worker
drt start --config app.json
```

and in another terminal, a slow request and a quick one beside it:

```
curl http://127.0.0.1:18539/slow &
curl http://127.0.0.1:18539/
```

`./demo.sh` runs both, which is how the gate runs it.

## What you should see

```
drt start: http listening on 127.0.0.1:18539
quick
quick
slow: done
```

## What it teaches

**A program serves one message at a time.** A host call made while
answering a request holds every later request until it returns. Work that
may take long (a webhook, a callback) belongs in another instance.

**A worker is a spawned instance with an inbox.** `worker.push` puts a
message on the worker's `inbox`. The worker is given only the grants its
work needs; here it needs none.

**The answer comes back the same way.** `host.ref()` is an address for
this instance. The parent sends it with the job, the worker binds it with
`endpoint.bind` and pushes its answer, and the answer lands on the
parent's `inbox`. The parent waits on its requests and its inbox together,
and replies to the connection the answer names.

**The connection waits for its reply.** The listener holds a request open
for `conn_deadline_ms` (10 seconds unless the config says otherwise), so
work that may run longer answers at once and is asked about later.

**A wait can end on a clock.** `queue.wait({...}, ms)` returns nothing
when `ms` pass with no message, which is how a program retries later or
expires what is pending: `30-signaling-room` and `31-streaming-responses`
both do.
