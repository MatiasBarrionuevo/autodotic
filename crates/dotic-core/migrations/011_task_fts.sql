-- Full-text index over each task's title, notes and out_of_scope, for the
-- duplicate candidates an agent's create_task is checked against. It holds
-- no text of its own (content='tasks'): triggers keep it in step with the
-- tasks table, and 'rebuild' indexes the tasks that already exist.

CREATE VIRTUAL TABLE tasks_fts USING fts5(
    title, notes, out_of_scope,
    content='tasks', content_rowid='id',
    tokenize='porter unicode61 remove_diacritics 2'
);

CREATE TRIGGER tasks_fts_insert AFTER INSERT ON tasks BEGIN
    INSERT INTO tasks_fts(rowid, title, notes, out_of_scope)
    VALUES (new.id, new.title, new.notes, new.out_of_scope);
END;

CREATE TRIGGER tasks_fts_delete AFTER DELETE ON tasks BEGIN
    INSERT INTO tasks_fts(tasks_fts, rowid, title, notes, out_of_scope)
    VALUES ('delete', old.id, old.title, old.notes, old.out_of_scope);
END;

CREATE TRIGGER tasks_fts_update AFTER UPDATE OF title, notes, out_of_scope ON tasks BEGIN
    INSERT INTO tasks_fts(tasks_fts, rowid, title, notes, out_of_scope)
    VALUES ('delete', old.id, old.title, old.notes, old.out_of_scope);
    INSERT INTO tasks_fts(rowid, title, notes, out_of_scope)
    VALUES (new.id, new.title, new.notes, new.out_of_scope);
END;

INSERT INTO tasks_fts(tasks_fts) VALUES ('rebuild');
