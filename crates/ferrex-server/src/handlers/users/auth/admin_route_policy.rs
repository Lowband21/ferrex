//! What each administrative route asks for. The consoles read the same table,
//! so that they offer nothing that is refused here.

use axum::http::Method;
use ferrex_console::{access, ask};

/// Permissions of which one is enough. The admin role needs none, and nobody
/// else gets to a route where the list is empty or that is not in the table.
pub(super) fn needed(
    method: &Method,
    route: &str,
) -> Option<&'static [&'static str]> {
    let method = match *method {
        Method::GET => ask::Method::Get,
        Method::POST => ask::Method::Post,
        Method::PUT => ask::Method::Put,
        Method::DELETE => ask::Method::Delete,
        _ => return None,
    };
    access::needed(method, route)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::v1::admin_routes;
    use ferrex_console::health;
    use ferrex_core::application::rbac_bootstrap::is_offered;
    use std::collections::HashMap;

    /// By the number of each route, what stands between `before` and the next
    /// quotation mark. Axum tells its routes only where it prints them.
    fn by_number<'a>(
        printed: &'a str,
        before: &str,
    ) -> HashMap<&'a str, &'a str> {
        let routes = printed.split("RouteId(").skip(1).map(|route| {
            let (number, rest) = route.split_once(')').unwrap();
            let (_, rest) = rest.split_once(before).unwrap();
            (number, rest.split_once('"').unwrap().0)
        });
        routes.collect()
    }

    #[test]
    fn no_administrative_route_is_missing_in_the_table() {
        let printed = format!("{:?}", admin_routes());
        let (routes, _) = printed.split_once("fallback_router").unwrap();
        let (methods, paths) = routes.split_once("node: Node").unwrap();
        let methods = by_number(methods, "allow_header: Bytes(b\"");
        let paths = by_number(paths, "\"");
        assert!(paths.values().any(|path| *path == health::HEALTH));
        let mut missing = Vec::new();
        for (number, path) in paths {
            // Every GET answers HEAD as well.
            for method in methods[number].split(',').filter(|m| *m != "HEAD") {
                match needed(&method.parse().unwrap(), path) {
                    None => missing.push(format!("{method} {path}")),
                    Some(all) => {
                        let mut all = all.iter();
                        assert!(all.all(|right| is_offered(right)), "{path}");
                    }
                }
            }
        }
        let table = "crates/ferrex-console/src/access.rs";
        assert!(missing.is_empty(), "add them to {table}: {missing:#?}");
    }
}
