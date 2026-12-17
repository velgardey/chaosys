use super::Lab;

const PRICE_KEY: &str = "price:book";
const STALE_PRICE: i64 = 7500;
const STALE_TTL_MS: &str = "15000";

// Redis executes the value and TTL checks atomically with the read or delete.
const INSPECT_PRICE: &str = r"
local value = redis.call('GET', KEYS[1])
if not value then return 'miss' end
local ttl = redis.call('PTTL', KEYS[1])
if value ~= ARGV[1] or ttl < 0 or ttl > tonumber(ARGV[2]) then
    return 'unexpected'
end
if ARGV[3] == 'clear' then
    redis.call('DEL', KEYS[1])
    return 'cleared'
end
if ttl == 0 then return 'miss' end
return value
";

pub(super) async fn setup(lab: &mut Lab) -> Result<(), String> {
    match lab.redis(&["EXISTS", PRICE_KEY]).await?.as_str() {
        "0" => Ok(()),
        response => Err(format!(
            "expected an empty Redis key {PRICE_KEY}, got {response:?}"
        )),
    }
}

pub(super) async fn activate(lab: &mut Lab) -> Result<(), String> {
    let stale = STALE_PRICE.to_string();
    let response = lab
        .redis(&["SET", PRICE_KEY, &stale, "NX", "PX", STALE_TTL_MS])
        .await?;
    if response == "OK" {
        Ok(())
    } else {
        Err(format!(
            "could not set the Redis stale price, got {response:?}"
        ))
    }
}

pub(super) async fn clear(lab: &mut Lab) -> Result<(), String> {
    let response = inspect(lab, "clear").await?;
    match response.as_str() {
        "miss" | "cleared" => Ok(()),
        _ => Err(format!(
            "could not clear the Redis stale price, got {response:?}"
        )),
    }
}

pub(super) async fn price(lab: &mut Lab) -> Result<i64, String> {
    let response = inspect(lab, "read").await?;
    if let Some(price) = cached_price(&response)? {
        return Ok(price);
    }

    lab.pg("SELECT price_cents FROM inventory WHERE sku='book'")
        .await?
        .parse()
        .map_err(|error| format!("invalid authoritative book price: {error}"))
}

async fn inspect(lab: &mut Lab, action: &str) -> Result<String, String> {
    let stale = STALE_PRICE.to_string();
    lab.redis(&[
        "EVAL",
        INSPECT_PRICE,
        "1",
        PRICE_KEY,
        &stale,
        STALE_TTL_MS,
        action,
    ])
    .await
}

fn cached_price(response: &str) -> Result<Option<i64>, String> {
    match response {
        "miss" => Ok(None),
        _ if response.parse::<i64>() == Ok(STALE_PRICE) => Ok(Some(STALE_PRICE)),
        _ => Err(format!("unexpected Redis price response: {response:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_miss_is_distinct_from_a_live_stale_price() {
        assert_eq!(cached_price("miss").unwrap(), None);
        assert_eq!(cached_price("7500").unwrap(), Some(7500));
    }

    #[test]
    fn unexpected_redis_replies_fail_instead_of_serving_or_masking_the_fault() {
        for response in [
            "unexpected",
            "cleared",
            "",
            "10000",
            "ERR Redis unavailable",
        ] {
            assert!(cached_price(response).is_err(), "{response:?}");
        }
    }
}
