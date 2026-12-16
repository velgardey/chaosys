network_incidents() {
  local result id baseline during recovered
  result=$(compose exec -T probe node --experimental-strip-types --input-type=module-typescript < "$here/network.ts") || return
  while read -r id baseline during recovered; do
    emit "$id" "$baseline" "$during" "$recovered"
  done <<< "$result"
}
