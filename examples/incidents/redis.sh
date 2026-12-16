#!/usr/bin/env bash

redis_cli() {
  local node=$1
  shift
  compose exec -T "$node" redis-cli --raw "$@"
}

redis_wait_state() {
  local node=$1 expected=$2 info attempt
  for ((attempt = 0; attempt < 30; attempt++)); do
    if info=$(redis_cli "$node" CLUSTER INFO) &&
      grep -qx "cluster_state:$expected" <<< "${info//$'\r'/}"; then
      echo "$node cluster_state:$expected"
      return 0
    fi
    sleep 1
  done
  printf '%s did not reach cluster_state:%s\n' "$node" "$expected" >&2
  return 1
}

redis_assert_reply() {
  local expected=$1 reply
  shift
  reply=$(redis_cli "$@") || return 1
  if [[ $reply != "$expected" ]]; then
    printf 'Redis %s returned %q, expected %q\n' "$*" "$reply" "$expected" >&2
    return 1
  fi
}

# The hash tags map to different primaries. A read error only counts as
# cluster-wide unavailability if Redis explicitly reports CLUSTERDOWN.
surviving_reads() {
  local first second count=0 reply
  first=$(redis_cli redis1 GET '{bar}:rollout') || return 1
  second=$(redis_cli redis2 GET '{test}:rollout') || return 1
  for reply in "$first" "$second"; do
    case "$reply" in
      retained) count=$((count + 1)) ;;
      'CLUSTERDOWN The cluster is down') echo "$reply" >&2 ;;
      *) echo "Unexpected Redis read: $reply" >&2; return 1 ;;
    esac
  done
  echo "$count"
}

redis_incidents() {
  local before during after
  local rollout_key='{bar}:rollout' unavailable_node_key='{foo}:rollout'
  local cache_key='{bar}:cache' reply addresses node address attempt
  local -a nodes=()

  # CLUSTER MEET requires IP addresses. Resolve only the fixed Compose service names.
  addresses=$(compose exec -T redis1 sh -c 'getent hosts redis1 redis2 redis3') || return 1
  for node in redis1 redis2 redis3; do
    address=$(awk -v node="$node" '$2 == node { print $1; exit }' <<< "$addresses")
    [[ -n $address ]] || return 1
    nodes+=("$address:6379")
  done
  redis_cli redis1 --cluster create "${nodes[@]}" --cluster-replicas 0 --cluster-yes || return 1
  redis_wait_state redis1 ok || return 1

  redis_wait_state redis2 ok
  redis_wait_state redis3 ok
  redis_assert_reply OK redis1 SET "$rollout_key" retained
  redis_assert_reply OK redis2 SET '{test}:rollout' retained
  redis_assert_reply OK redis3 SET "$unavailable_node_key" retained-c
  before=$(surviving_reads)
  compose stop -t 5 redis3
  redis_wait_state redis1 fail
  redis_wait_state redis2 fail
  during=$(surviving_reads)
  compose start redis3
  for node in redis1 redis2 redis3; do redis_wait_state "$node" ok; done
  after=$(surviving_reads)
  redis_assert_reply retained-c redis3 GET "$unavailable_node_key"
  emit redis-rollout "$before" "$during" "$after"

  redis_assert_reply OK redis1 SET "$cache_key" cached-v1 EX 5 || return 1
  redis_assert_reply cached-v1 redis1 GET "$cache_key" || return 1
  for ((attempt = 0; attempt < 10; attempt++)); do
    reply=$(redis_cli redis1 GET "$cache_key") || return 1
    [[ -z $reply ]] && break
    sleep 1
  done
  redis_assert_reply '' redis1 GET "$cache_key" || return 1
  redis_assert_reply 0 redis1 EXISTS "$cache_key" || return 1
  redis_assert_reply OK redis1 SET "$cache_key" cached-v2 || return 1
  redis_assert_reply cached-v2 redis1 GET "$cache_key" || return 1
  emit redis-expiry 1 0 1
}
