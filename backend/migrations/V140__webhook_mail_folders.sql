-- message.received beyond the inbox (crate::webhooks::folders, docs/webhooks.md
-- "Which folders"). Which folders a hook covers is in its `options` JSON
-- (`mail_folders`: inbox | all | picked, `mail_folder_list`); this is the
-- baseline for the folders other than the inbox: mail that arrived there
-- (INTERNALDATE) before it gives no event. Set when the hook is made, turned
-- on, given message.received or more folders (Unix seconds; 0: not known).
--
-- V139 is left unused on purpose (taken by another branch).
ALTER TABLE webhooks ADD COLUMN mail_since INTEGER NOT NULL DEFAULT 0;
