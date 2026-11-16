use std::{
    net::IpAddr,
    time::{Duration, Instant},
};

use hs_gateway::ratelimit::RateLimiter;

#[test]
fn bucket_allows_burst_then_refills() {
    let limiter = RateLimiter::new(2.0, 3.0); // 2/s, burst 3
    let ip: IpAddr = "10.0.0.1".parse().unwrap();
    let t0 = Instant::now();
    for _ in 0..3 {
        assert!(limiter.check_at(ip, t0).is_ok());
    }
    let wait = limiter.check_at(ip, t0).unwrap_err();
    assert!(
        wait > Duration::ZERO && wait <= Duration::from_millis(500),
        "{wait:?}"
    );

    // Half a second later one token is back.
    let t1 = t0 + Duration::from_millis(500);
    assert!(limiter.check_at(ip, t1).is_ok());
    assert!(limiter.check_at(ip, t1).is_err());
}

#[test]
fn clients_are_independent() {
    let limiter = RateLimiter::new(1.0, 1.0);
    let t = Instant::now();
    assert!(limiter.check_at("10.0.0.1".parse().unwrap(), t).is_ok());
    assert!(limiter.check_at("10.0.0.1".parse().unwrap(), t).is_err());
    assert!(limiter.check_at("10.0.0.2".parse().unwrap(), t).is_ok());
}
