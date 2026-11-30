-- Per node: the hidden server whose files hold the node's cache of Hytale server builds. The
-- extension creates it (suspended, owned by an admin); deleting the server clears the cache.
CREATE TABLE dev_caloptreyx_hytaleauth_cache_servers (
    node_uuid uuid NOT NULL PRIMARY KEY REFERENCES nodes(uuid) ON DELETE CASCADE,
    server_uuid uuid NOT NULL UNIQUE REFERENCES servers(uuid) ON DELETE CASCADE,
    created TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Per node and patchline: the build in the cache, or the one being fetched into it.
CREATE TABLE dev_caloptreyx_hytaleauth_cache_builds (
    node_uuid uuid NOT NULL
        REFERENCES dev_caloptreyx_hytaleauth_cache_servers(node_uuid) ON DELETE CASCADE,
    patchline VARCHAR(128) NOT NULL,
    version VARCHAR(128) NOT NULL,
    -- from Hytale's manifest, never from the node
    sha256 VARCHAR(64) NOT NULL,
    size BIGINT,
    -- filling, ready or failed
    state VARCHAR(7) NOT NULL,
    error TEXT,
    started TIMESTAMPTZ NOT NULL DEFAULT now(),
    filled TIMESTAMPTZ,
    verified TIMESTAMPTZ,
    PRIMARY KEY (node_uuid, patchline)
);
