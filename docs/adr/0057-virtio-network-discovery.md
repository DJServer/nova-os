# 0057 Virtio network discovery

The boot console probes PCI bus zero on demand over x86 configuration mechanism 1. HAL owns the address/data port pair for the duration of the call. The kernel calls it on the BSP with interrupts masked and tasks retired.

The supported QEMU adapter is transitional Virtio Ethernet. HAL requires firmware-enabled I/O decoding and a valid I/O BAR. It walks the conventional capability list with a bounded traversal to choose the network configuration offset from MSI-X state, then reads the MAC address and, when offered, the link bit. The probe performs no device configuration writes and allocates no DMA memory. [Virtio 1.2, PCI transport and network configuration](https://docs.oasis-open.org/virtio/virtio/v1.2/virtio-v1.2.html)

The console runner's `--net` switch attaches the legacy interface to QEMU's restricted user backend. Other launch modes default to no adapter. The first driver stage covers discovery and configuration. Queue setup, packet I/O and protocol handling remain separate steps. [QEMU network options](https://www.qemu.org/docs/master/system/qemu-manpage.html)
