# 0056 HTTPS package retrieval

The host fetches the signed index and an explicitly requested package version using curl and reuses the local verifier and data-disk writer. The guest retains its existing installation and update flow.

Network indexes use version 2 with an Ed25519-signed validity window of at most seven days. The verifier checks the host clock before fetching the selected package and before staging it. This bounds how long an unchanged snapshot remains usable. Replay within the signed window remains possible. Untimed snapshots retain their local offline path. The publisher can reproduce a version 2 index by supplying the same timestamps, key and package inputs.
