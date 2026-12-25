//! The connection to PostgreSQL.

section! {
    "database", "Database", "How Ferrex reaches PostgreSQL.";

    ADDRESS: Option<String> = "database.address" {
        "Address",
        "A PostgreSQL address such as postgresql://ferrex:password@db/ferrex. Leave it empty to use the database that Ferrex brings along.",
        Kind::Secret { min: 1 },
        Fallback::Text(""),
        place: Place::Machine,
        older: [OlderName::Same("DATABASE_URL")],
    }
    MOST_CONNECTIONS: u32 = "database.connections.most" {
        "Most connections",
        "Stay below what the database allows. Its own limit is often 100 for all programs together.",
        Kind::Number { min: 5, max: 1000, unit: "connections", automatic: false },
        Fallback::Number(100),
        level: Level::Advanced,
        older: [OlderName::Same("DB_MAX_CONNECTIONS")],
    }
    KEPT_CONNECTIONS: u32 = "database.connections.kept" {
        "Connections kept open",
        "Open connections make the first request after a quiet time quicker.",
        Kind::Number { min: 0, max: 100, unit: "connections", automatic: false },
        Fallback::Number(5),
        level: Level::Advanced,
        older: [OlderName::Same("DB_MIN_CONNECTIONS")],
    }
}
