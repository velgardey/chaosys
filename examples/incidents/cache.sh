# A catalog update commits to PostgreSQL but the cache invalidation is skipped.
# Reading the old value still succeeds, which makes a ping-only check misleading.
cache_incident() {
    local key='{bar}:price' before during after authoritative
    incident_psql -c 'CREATE TABLE prices (sku int PRIMARY KEY, cents int NOT NULL);
                      INSERT INTO prices VALUES (1, 10000)'
    authoritative=$(incident_psql -c 'SELECT cents FROM prices WHERE sku=1')
    redis_assert_reply OK redis1 SET "$key" "$authoritative"
    before=$(price_difference "$key")
    incident_psql -c 'UPDATE prices SET cents = 12500 WHERE sku=1'
    during=$(price_difference "$key")
    authoritative=$(incident_psql -c 'SELECT cents FROM prices WHERE sku=1')
    redis_assert_reply OK redis1 SET "$key" "$authoritative"
    after=$(price_difference "$key")
    emit cache-stale "$before" "$during" "$after"
}

price_difference() {
    local current cached
    current=$(incident_psql -c 'SELECT cents FROM prices WHERE sku=1') || return 1
    cached=$(redis_cli redis1 GET "$1") || return 1
    [[ $current =~ ^[0-9]+$ && $cached =~ ^[0-9]+$ ]] || return 1
    echo "$((current - cached))"
}
