-- Retained values for the plugin bus (ADR 0052).
--
-- Keyed by (topic, scope, key), where `scope` is '' for core-scoped topics and the
-- workspace id for workspace-scoped topics, and `key` is prefixed by the host with
-- `<publisher>/<plugin-key>` so one plugin never overwrites another's value.
CREATE TABLE bus_retained (
    topic     TEXT NOT NULL,
    scope     TEXT NOT NULL DEFAULT '',
    key       TEXT NOT NULL,
    publisher TEXT NOT NULL,
    kind      TEXT NOT NULL,
    data      TEXT NOT NULL,
    time      TEXT NOT NULL,
    PRIMARY KEY (topic, scope, key)
) STRICT;

CREATE INDEX bus_retained_by_publisher ON bus_retained (publisher);
CREATE INDEX bus_retained_by_scope ON bus_retained (scope) WHERE scope != '';

-- Move existing plan-limit snapshots into the retained store so the usage meter shows the
-- same values after upgrading (ADR 0052). `provider_limits` itself is removed in C3.
INSERT OR REPLACE INTO bus_retained (topic, scope, key, publisher, kind, data, time)
SELECT
    'contract:kumikit.usage@1/limits',
    '',
    'kumikit.usage/' || provider,
    'kumikit.usage',
    'limits',
    CASE
        WHEN limits IS NOT NULL THEN
            json_object('provider', provider, 'limits', json(limits), 'observed', observed)
        ELSE
            json_object('provider', provider, 'observed', observed)
    END,
    observed
FROM provider_limits;
