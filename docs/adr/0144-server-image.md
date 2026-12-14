# 0144 — Verify the manager on a public console image

The ordinary release archive still boots the four-task demonstration.
Build a separate server image with the serial-console kernel, default
user programs and a catalog containing the shell, hello and the resource
manager. Omit the test supervisor, fault fixtures and desktop. There is
no period probe, private measurement gate or debug exit in this image.

Use one disk image for both boots of the 64-tenant scenario. The host
prepares a scratch V2 volume and installs the workload with the existing
package builder. Interact over the public console. After the manager
returns, require the halt message before closing the QEMU multiplexer
with Ctrl-A X and checking status zero. Inspect the V2 state after each
shutdown with the same host verifier as the probe scenario.

Write adjacent feature and SHA-256 manifests for the server, ordinary
and selected acceptance images. They describe local build outputs. They
are neither signed attestations nor authorization to publish a release.
The physical controller, DMA boundary, recovery and independent sign-off
remain release gates.
