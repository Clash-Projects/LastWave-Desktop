# Local ksni patch

Based on ksni 0.3.8 (Unlicense).

The blocking tray API initializes its D-Bus connection on the service thread
and reports initialization success or failure back to the caller. zbus can
select Tokio when connection creation runs under LastWave's UI-thread runtime
guard, even though ksni uses async-io. Moving that connection to the service
thread then panics during D-Bus cleanup because no Tokio runtime is entered
there. Initializing and running the connection on the same worker avoids the
runtime mismatch while preserving synchronous startup errors.
