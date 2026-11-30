-- The session token a server got at its start, encrypted with the panel's key, kept only to end
-- the game session once no run of the server uses it (next start, stop, deletion).
ALTER TABLE dev_caloptreyx_hytaleauth_servers ADD COLUMN session_token BYTEA;
