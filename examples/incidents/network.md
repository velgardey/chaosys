# Network incidents

Each probe connects through a private, short-lived loopback relay in the probe container. The relay forwards a PostgreSQL startup request or Redis PING to the actual service. It requires PostgreSQL AuthenticationOk or Redis PONG before it forwards, withholds or resets a response. A failed upstream connection cannot qualify as the intended fault.

The client requires a 1.5-second idle timeout in the first case and ECONNRESET in the second. Recovery uses fresh connections. The count of successful protocol checks must be **2 → 0 → 2** in both cases. These checks establish protocol responsiveness. They do not verify query results, reconnection of existing pools or kernel-level packet loss. The host networking configuration stays unchanged.
