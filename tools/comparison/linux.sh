#!/bin/sh
# Run from the workspace root. Use an already present Linux image.
set -eu
image=${NOVA_NODE_IMAGE:-sha256:16e22a550f3863206a3f701448c45f7912c6896a62de43add43bb9c86130c3e2}
echo 'mode,arch,kernel,node,quota_us,period_us,cpuset,load,trial,elapsed_ns,group_cpu_us,throttled_periods,n,p50_ns,p95_ns,p99_ns,p999_ns,max_ns'
for mode in default quota pinned; do
    case "$mode" in
        default) set -- ;;
        quota) set -- --cpus=1 ;;
        pinned) set -- --cpuset-cpus=0 ;;
    esac
    docker run --rm --pull=never -i --network none --read-only --cap-drop ALL \
        --security-opt no-new-privileges --user node --pids-limit 64 --memory 256m \
        "$@" "$image" node --input-type=module - "$mode" < tools/comparison/linux.mjs
done
