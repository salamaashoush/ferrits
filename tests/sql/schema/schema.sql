-- The schema this program is checked against. Nothing here runs: it is read by
-- postgres's own parser while the program compiles, and what it says is what
-- `SELECT *` answers.
CREATE TABLE people (
  id integer PRIMARY KEY,
  name text NOT NULL,
  score double precision NOT NULL,
  note text
);

CREATE TABLE tags (
  person integer NOT NULL,
  tag text NOT NULL
);
