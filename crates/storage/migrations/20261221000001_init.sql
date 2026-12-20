-- Projects own an immutable blueprint history and a sandbox dataset.

CREATE TABLE projects (
    id               TEXT PRIMARY KEY,
    name             TEXT NOT NULL CHECK (char_length(name) BETWEEN 1 AND 80),
    current_version  INTEGER NOT NULL DEFAULT 1 CHECK (current_version >= 1),
    chaos            JSONB NOT NULL DEFAULT '{}'::jsonb,
    owner_token_hash TEXT NOT NULL,
    jwt_secret       BYTEA NOT NULL,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at       TIMESTAMPTZ NOT NULL
);

CREATE INDEX projects_expires_at_idx ON projects (expires_at);

-- Append-only blueprint snapshots. Rows are never updated; rollback inserts a new version.

CREATE TABLE blueprint_versions (
    project_id     TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    version        INTEGER NOT NULL CHECK (version >= 1),
    parent_version INTEGER CHECK (parent_version IS NULL OR parent_version >= 1),
    created_by     TEXT NOT NULL CHECK (created_by IN ('import', 'user_edit', 'ai_revision', 'rollback')),
    change_summary TEXT NOT NULL DEFAULT '',
    blueprint      JSONB NOT NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (project_id, version)
);

CREATE FUNCTION blueprint_versions_forbid_update() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'blueprint_versions rows are immutable';
END;
$$;

CREATE TRIGGER blueprint_versions_immutable
BEFORE UPDATE ON blueprint_versions
FOR EACH ROW EXECUTE FUNCTION blueprint_versions_forbid_update();

-- Per-resource key counters for increment ID strategies.

CREATE TABLE resource_counters (
    project_id    TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    resource_name TEXT NOT NULL,
    next_value    BIGINT NOT NULL DEFAULT 1 CHECK (next_value >= 1),
    PRIMARY KEY (project_id, resource_name)
);

-- Stateful mock records. `record_key` is the resource primary key rendered as text.

CREATE TABLE mock_records (
    id            BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id    TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    resource_name TEXT NOT NULL,
    record_key    TEXT NOT NULL,
    data          JSONB NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT mock_records_project_resource_key UNIQUE (project_id, resource_name, record_key)
);

CREATE INDEX mock_records_project_resource_idx ON mock_records (project_id, resource_name, id);

-- HTTP telemetry. duration_ms excludes simulated chaos delay.

CREATE TABLE request_logs (
    id                  BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    project_id          TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    received_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    method              TEXT NOT NULL,
    path                TEXT NOT NULL,
    query               TEXT,
    endpoint_id         TEXT,
    status              INTEGER NOT NULL,
    duration_ms         BIGINT NOT NULL CHECK (duration_ms >= 0),
    simulated_delay_ms  BIGINT NOT NULL DEFAULT 0 CHECK (simulated_delay_ms >= 0),
    chaos               JSONB NOT NULL DEFAULT '[]'::jsonb,
    origin              TEXT NOT NULL DEFAULT 'external' CHECK (origin IN ('external', 'workspace', 'mcp')),
    client_ip_hash      TEXT,
    request_headers     JSONB NOT NULL DEFAULT '{}'::jsonb,
    request_body        TEXT,
    response_body       TEXT,
    response_size_bytes BIGINT NOT NULL DEFAULT 0 CHECK (response_size_bytes >= 0)
);

CREATE INDEX request_logs_project_id_idx ON request_logs (project_id, id DESC);
