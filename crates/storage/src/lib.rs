use cudots_core::errors::CudotsError;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DbNode {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub path: String,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
    pub metadata: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DbEdge {
    pub source_id: String,
    pub target_id: String,
    pub kind: String,
    pub provenance: String,
    pub confidence: f32,
}

pub struct Storage {
    conn: Mutex<Connection>,
}

impl Storage {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, CudotsError> {
        let conn = Connection::open(path).map_err(|e| {
            CudotsError::ConfigError(format!("Failed to open SQLite database: {}", e))
        })?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    pub fn in_memory() -> Result<Self, CudotsError> {
        let conn = Connection::open_in_memory().map_err(|e| {
            CudotsError::ConfigError(format!("Failed to open in-memory SQLite: {}", e))
        })?;
        let storage = Self {
            conn: Mutex::new(conn),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    fn init_schema(&self) -> Result<(), CudotsError> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS nodes (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                name TEXT NOT NULL,
                path TEXT NOT NULL,
                start_line INTEGER,
                end_line INTEGER,
                metadata TEXT,
                updated_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_nodes_kind ON nodes(kind);
            CREATE INDEX IF NOT EXISTS idx_nodes_name ON nodes(name);
            CREATE INDEX IF NOT EXISTS idx_nodes_path ON nodes(path);

            CREATE TABLE IF NOT EXISTS edges (
                source_id TEXT NOT NULL,
                target_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                provenance TEXT NOT NULL,
                confidence REAL NOT NULL DEFAULT 1.0,
                PRIMARY KEY (source_id, target_id, kind)
            );

            CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(source_id);
            CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id);
            CREATE INDEX IF NOT EXISTS idx_edges_kind ON edges(kind);

            CREATE TABLE IF NOT EXISTS file_hashes (
                path TEXT PRIMARY KEY,
                content_hash TEXT NOT NULL,
                last_indexed INTEGER NOT NULL
            );
            "#,
        )
        .map_err(|e| {
            CudotsError::ConfigError(format!("Failed to initialize database schema: {}", e))
        })?;

        Ok(())
    }

    pub fn insert_node(&self, node: &DbNode) -> Result<(), CudotsError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO nodes (id, kind, name, path, start_line, end_line, metadata, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                name = excluded.name,
                path = excluded.path,
                start_line = excluded.start_line,
                end_line = excluded.end_line,
                metadata = excluded.metadata,
                updated_at = excluded.updated_at",
            params![
                node.id,
                node.kind,
                node.name,
                node.path,
                node.start_line,
                node.end_line,
                node.metadata,
                now
            ],
        )
        .map_err(|e| CudotsError::ConfigError(format!("Error inserting node: {}", e)))?;

        Ok(())
    }

    pub fn insert_edge(&self, edge: &DbEdge) -> Result<(), CudotsError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO edges (source_id, target_id, kind, provenance, confidence)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(source_id, target_id, kind) DO UPDATE SET
                provenance = excluded.provenance,
                confidence = excluded.confidence",
            params![
                edge.source_id,
                edge.target_id,
                edge.kind,
                edge.provenance,
                edge.confidence
            ],
        )
        .map_err(|e| CudotsError::ConfigError(format!("Error inserting edge: {}", e)))?;

        Ok(())
    }

    pub fn delete_nodes_and_edges_for_path(&self, path: &str) -> Result<(), CudotsError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM edges WHERE source_id IN (SELECT id FROM nodes WHERE path = ?1)
             OR target_id IN (SELECT id FROM nodes WHERE path = ?1)",
            params![path],
        )
        .map_err(|e| CudotsError::ConfigError(format!("Error deleting edges for path: {}", e)))?;

        conn.execute("DELETE FROM nodes WHERE path = ?1", params![path])
            .map_err(|e| {
                CudotsError::ConfigError(format!("Error deleting nodes for path: {}", e))
            })?;

        Ok(())
    }

    pub fn delete_edges_by_provenance(&self, provenance: &str) -> Result<(), CudotsError> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM edges WHERE provenance = ?1",
            params![provenance],
        )
        .map_err(|e| CudotsError::ConfigError(format!("Error deleting edges: {}", e)))?;

        Ok(())
    }

    pub fn get_file_hash(&self, path: &str) -> Result<Option<String>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT content_hash FROM file_hashes WHERE path = ?1")
            .map_err(|e| CudotsError::ConfigError(format!("Prepare query failed: {}", e)))?;

        let mut rows = stmt
            .query(params![path])
            .map_err(|e| CudotsError::ConfigError(format!("Query failed: {}", e)))?;

        if let Some(row) = rows
            .next()
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?
        {
            let hash: String = row
                .get(0)
                .map_err(|e| CudotsError::ConfigError(e.to_string()))?;
            Ok(Some(hash))
        } else {
            Ok(None)
        }
    }

    pub fn set_file_hash(&self, path: &str, hash: &str) -> Result<(), CudotsError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO file_hashes (path, content_hash, last_indexed)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET
                content_hash = excluded.content_hash,
                last_indexed = excluded.last_indexed",
            params![path, hash, now],
        )
        .map_err(|e| CudotsError::ConfigError(format!("Failed to set file hash: {}", e)))?;

        Ok(())
    }

    pub fn find_nodes_by_name(&self, name: &str) -> Result<Vec<DbNode>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, name, path, start_line, end_line, metadata
                 FROM nodes WHERE name = ?1 OR name LIKE ?2 LIMIT 50",
            )
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let pattern = format!("%{}%", name);
        let rows = stmt
            .query_map(params![name, pattern], |row| {
                Ok(DbNode {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    name: row.get(2)?,
                    path: row.get(3)?,
                    start_line: row.get(4)?,
                    end_line: row.get(5)?,
                    metadata: row.get(6)?,
                })
            })
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CudotsError::ConfigError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn get_node(&self, id: &str) -> Result<Option<DbNode>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, name, path, start_line, end_line, metadata
                 FROM nodes WHERE id = ?1",
            )
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let mut rows = stmt
            .query(params![id])
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        if let Some(row) = rows
            .next()
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?
        {
            Ok(Some(DbNode {
                id: row
                    .get(0)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
                kind: row
                    .get(1)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
                name: row
                    .get(2)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
                path: row
                    .get(3)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
                start_line: row
                    .get(4)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
                end_line: row
                    .get(5)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
                metadata: row
                    .get(6)
                    .map_err(|e| CudotsError::ConfigError(e.to_string()))?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn get_outgoing_edges(&self, source_id: &str) -> Result<Vec<DbEdge>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT source_id, target_id, kind, provenance, confidence
                 FROM edges WHERE source_id = ?1",
            )
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let rows = stmt
            .query_map(params![source_id], |row| {
                Ok(DbEdge {
                    source_id: row.get(0)?,
                    target_id: row.get(1)?,
                    kind: row.get(2)?,
                    provenance: row.get(3)?,
                    confidence: row.get(4)?,
                })
            })
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CudotsError::ConfigError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn get_incoming_edges(&self, target_id: &str) -> Result<Vec<DbEdge>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT source_id, target_id, kind, provenance, confidence
                 FROM edges WHERE target_id = ?1",
            )
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let rows = stmt
            .query_map(params![target_id], |row| {
                Ok(DbEdge {
                    source_id: row.get(0)?,
                    target_id: row.get(1)?,
                    kind: row.get(2)?,
                    provenance: row.get(3)?,
                    confidence: row.get(4)?,
                })
            })
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CudotsError::ConfigError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn get_all_nodes(&self, limit: usize) -> Result<Vec<DbNode>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, name, path, start_line, end_line, metadata
                 FROM nodes ORDER BY kind, path LIMIT ?1",
            )
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(DbNode {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    name: row.get(2)?,
                    path: row.get(3)?,
                    start_line: row.get(4)?,
                    end_line: row.get(5)?,
                    metadata: row.get(6)?,
                })
            })
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CudotsError::ConfigError(e.to_string()))?);
        }
        Ok(out)
    }

    pub fn get_all_edges(&self, limit: usize) -> Result<Vec<DbEdge>, CudotsError> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT source_id, target_id, kind, provenance, confidence
                 FROM edges LIMIT ?1",
            )
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(DbEdge {
                    source_id: row.get(0)?,
                    target_id: row.get(1)?,
                    kind: row.get(2)?,
                    provenance: row.get(3)?,
                    confidence: row.get(4)?,
                })
            })
            .map_err(|e| CudotsError::ConfigError(e.to_string()))?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(|e| CudotsError::ConfigError(e.to_string()))?);
        }
        Ok(out)
    }
}
