--- user
Can you check why the nightly Jira sync failed?
--- assistant
I looked at the last **three** runs of the *nightly sync* job.

## What failed

1. The `jira-export` step timed out after `300 s`.
2. The retry hit HTTP `429 Too Many Requests`.

> The 429 means the gateway is rate-limiting us, not that the data is wrong.

Details are in the [run log](https://example.invalid/runs/4821).
--- user
<b>Thanks!</b> paste this for me: {\rtf1\ansi {\field{\*\fldinst HYPERLINK "file:///C:/Windows"}}}
--- assistant
Here is a safer retry policy, with backoff:

```rust
fn backoff(attempt: u32) -> std::time::Duration {
    // 2^attempt seconds, capped at 5 minutes, plus jitter so jobs don't stampede
    let secs = 2u64.saturating_pow(attempt).min(300);
    std::time::Duration::from_secs(secs) + std::time::Duration::from_millis(fastrand_like(attempt) % 1000)
}
```

### Things I checked

- Gateway status: **healthy**
- Token expiry: not expired (`exp` is 6 days away)
- A very long line that must not be lost or break the layout: `curl -sS -H "Accept: application/json" "https://example.invalid/rest/api/3/search?jql=project%20%3D%20INT%20AND%20updated%20%3E%3D%20-1d&maxResults=100&fields=summary,status,assignee"`

| Run | Result | Duration |
|-----|--------|----------|
| 4819 | ok | 212 s |
| 4820 | timeout | 300 s |
| 4821 | 429 | 41 s |

Raw HTML must stay text: <script>alert('x')</script> <img src=x onerror=alert(1)>

These links must not open anything: [local file](file:///C:/Windows/System32) and [script](javascript:alert(1)). This one may, after confirmation: [docs](https://example.invalid/docs/retry).

Shall I *draft* a change to the job config? It would need your **approval** before I touch Jira. ✅
