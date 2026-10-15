//! One look of the Funnel watch at the public address, the way a player comes in (same
//! `grindwatch::funnel` code as the tracker on the server PC): the ingress addresses from the
//! public DNS, then `/api/v1/health` through each of them under the public name, past MagicDNS.
//! Changes nothing (no `funnel reset`):
//!
//!   cargo run --example funnelprobe -- [url] [address …]
//!
//! Default: the built-in market server. Addresses given are asked instead of the ones from the
//! public DNS.

use grindwatch::funnel::{self, Prober, Resolver};
use std::net::IpAddr;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let url = args.first().cloned().unwrap_or_else(|| grindwatch::market::BUILTIN_SERVER.to_string());
    let host = grindwatch::market_net::parse_url(&url).expect("https address").host;
    println!("address  {}", url);
    let given: Vec<IpAddr> = args.iter().skip(1).map(|a| a.parse().expect("IP address")).collect();
    let t = Instant::now();
    let addrs = if given.is_empty() { funnel::PublicDns.resolve(&host) } else { Ok(given.clone()) };
    match addrs {
        Ok(addrs) => {
            println!("dns      {:?} ({:.1?})", addrs, t.elapsed());
            for a in addrs {
                let t = Instant::now();
                println!("ingress  {:<16} {:?} ({:.1?})", a.to_string(), funnel::Ingress.probe(&url, a), t.elapsed());
            }
        }
        Err(e) => println!("dns      {}", e),
    }
    if given.is_empty() {
        let t = Instant::now();
        println!("check    {:?} ({:.1?})", funnel::check(&url, &funnel::PublicDns, &funnel::Ingress), t.elapsed());
    }
}
