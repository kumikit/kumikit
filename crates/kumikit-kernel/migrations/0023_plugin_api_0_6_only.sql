-- Schema 23: plugin API 0.6 only (ADR 0052, step C3).
--
-- 1. Plan limits live in the retained bus store since schema 21, which copied the rows.
-- 2. ADR 0047 questions become ADR 0052 §7 forms, and their answers form values, in the
--    approvals table and in the stored `approval.requested` and `approval.resolved`
--    events, so old threads keep showing what was asked and answered. The mapping is the
--    one the C2 adapter used: each question is a required property named by its id, with
--    `title` = header, `description` = question; options are `oneOf` entries
--    `{ const: label, description? }`; a multi-select question is a unique array of them;
--    `allowOther` is `x-other`. A multi-select answer is an array of strings, any other
--    answer its first value.
--
-- `json_patch('{}', …)` drops the members whose value is NULL, so absent optional fields
-- stay absent. `json(…)` keeps nested values JSON rather than strings.

DROP TABLE provider_limits;

-- Every questions array, in `approvals.questions` or an event's `$.approval.questions`,
-- with its form, computed once into a temporary table before anything is rewritten.
CREATE TEMP VIEW c3_question_sources AS
    SELECT 'approval' AS source, id AS key, questions AS questions
    FROM approvals
    WHERE questions IS NOT NULL AND json_array_length(questions) > 0
    UNION ALL
    SELECT 'event', thread || ':' || seq, json_extract(data, '$.approval.questions')
    FROM events
    WHERE kind = 'approval.requested'
      AND json_type(data, '$.approval.questions') = 'array'
      AND json_array_length(data, '$.approval.questions') > 0;

CREATE TEMP TABLE c3_forms AS
    SELECT
        s.source,
        s.key,
        json_object(
            'type', 'object',
            'properties', json((
                SELECT json_group_object(
                    json_extract(q.value, '$.id'),
                    json(json_patch('{}', json_object(
                        'title', json_extract(q.value, '$.header'),
                        'description', json_extract(q.value, '$.question'),
                        'type', CASE
                            WHEN coalesce(json_extract(q.value, '$.multiSelect'), 0) THEN 'array'
                            ELSE 'string'
                        END,
                        'uniqueItems', CASE
                            WHEN coalesce(json_extract(q.value, '$.multiSelect'), 0) THEN json('true')
                        END,
                        'items', CASE
                            WHEN coalesce(json_extract(q.value, '$.multiSelect'), 0)
                            THEN json_object('oneOf', json((
                                SELECT json_group_array(json(json_patch('{}', json_object(
                                    'const', json_extract(o.value, '$.label'),
                                    'description', json_extract(o.value, '$.description')
                                ))))
                                FROM json_each(q.value, '$.options') o
                            )))
                        END,
                        'oneOf', CASE
                            WHEN NOT coalesce(json_extract(q.value, '$.multiSelect'), 0)
                                AND coalesce(json_array_length(q.value, '$.options'), 0) > 0
                            THEN json((
                                SELECT json_group_array(json(json_patch('{}', json_object(
                                    'const', json_extract(o.value, '$.label'),
                                    'description', json_extract(o.value, '$.description')
                                ))))
                                FROM json_each(q.value, '$.options') o
                            ))
                        END,
                        'x-other', CASE
                            WHEN coalesce(json_extract(q.value, '$.allowOther'), 0)
                                AND (coalesce(json_extract(q.value, '$.multiSelect'), 0)
                                    OR coalesce(json_array_length(q.value, '$.options'), 0) > 0)
                            THEN json('true')
                        END
                    )))
                )
                FROM json_each(s.questions) q
            )),
            'required', json((
                SELECT json_group_array(json_extract(q.value, '$.id'))
                FROM json_each(s.questions) q
            ))
        ) AS form
    FROM c3_question_sources s;

-- Approvals asked before forms existed get one; later ones already have it.
UPDATE approvals
SET form = (SELECT f.form FROM c3_forms f WHERE f.source = 'approval' AND f.key = approvals.id)
WHERE form IS NULL
  AND questions IS NOT NULL
  AND json_array_length(questions) > 0;

UPDATE events
SET data = json_set(
    data,
    '$.approval.form',
    json((SELECT f.form FROM c3_forms f
          WHERE f.source = 'event' AND f.key = events.thread || ':' || events.seq))
)
WHERE kind = 'approval.requested'
  AND json_type(data, '$.approval.questions') = 'array'
  AND json_array_length(data, '$.approval.questions') > 0
  AND json_type(data, '$.approval.form') IS NULL;

-- Answers become values, read against the approval's questions (multi-select or not).
UPDATE events
SET data = json_set(
    data,
    '$.values',
    json((
        SELECT json_group_object(
            json_extract(a.value, '$.question'),
            CASE
                WHEN coalesce((
                    SELECT json_extract(q.value, '$.multiSelect')
                    FROM approvals ap, json_each(ap.questions) q
                    WHERE ap.id = json_extract(events.data, '$.approval')
                      AND json_extract(q.value, '$.id') = json_extract(a.value, '$.question')
                ), 0)
                THEN json(json_extract(a.value, '$.values'))
                ELSE json_extract(a.value, '$.values[0]')
            END
        )
        FROM json_each(events.data, '$.answers') a
        WHERE coalesce(json_array_length(a.value, '$.values'), 0) > 0
           OR coalesce((
                SELECT json_extract(q.value, '$.multiSelect')
                FROM approvals ap, json_each(ap.questions) q
                WHERE ap.id = json_extract(events.data, '$.approval')
                  AND json_extract(q.value, '$.id') = json_extract(a.value, '$.question')
              ), 0)
    ))
)
WHERE kind = 'approval.resolved'
  AND json_type(data, '$.answers') = 'array'
  AND json_type(data, '$.values') IS NULL;

UPDATE events
SET data = json_remove(data, '$.approval.questions')
WHERE kind = 'approval.requested' AND json_type(data, '$.approval.questions') IS NOT NULL;

UPDATE events
SET data = json_remove(data, '$.answers')
WHERE kind = 'approval.resolved' AND json_type(data, '$.answers') IS NOT NULL;

DROP TABLE c3_forms;
DROP VIEW c3_question_sources;

ALTER TABLE approvals DROP COLUMN questions;
