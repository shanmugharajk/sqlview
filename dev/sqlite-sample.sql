-- A lending library, built to try sqlview on SQLite: foreign keys (one-to-many,
-- many-to-many, self-referencing), a composite key, views, indexes, triggers,
-- and a few thousand rows of generated data. Build it with:
--
--   sqlite3 target/sample/library.db < dev/sqlite-sample.sql

PRAGMA foreign_keys = ON;

CREATE TABLE categories (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL UNIQUE,
    parent_id INTEGER REFERENCES categories (id)
);

CREATE TABLE authors (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    country    TEXT,
    born       INTEGER
);

CREATE TABLE books (
    id          INTEGER PRIMARY KEY,
    isbn        TEXT NOT NULL UNIQUE,
    title       TEXT NOT NULL,
    category_id INTEGER NOT NULL REFERENCES categories (id),
    published   INTEGER,
    pages       INTEGER CHECK (pages > 0),
    price       REAL NOT NULL DEFAULT 0,
    copies      INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE book_authors (
    book_id   INTEGER NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    author_id INTEGER NOT NULL REFERENCES authors (id),
    role      TEXT NOT NULL DEFAULT 'author',
    PRIMARY KEY (book_id, author_id)
);

CREATE TABLE staff (
    id         INTEGER PRIMARY KEY,
    name       TEXT NOT NULL,
    manager_id INTEGER REFERENCES staff (id),
    hired_on   TEXT NOT NULL
);

CREATE TABLE members (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    email     TEXT UNIQUE,
    city      TEXT,
    joined_on TEXT NOT NULL,
    active    INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE loans (
    id          INTEGER PRIMARY KEY,
    book_id     INTEGER NOT NULL REFERENCES books (id),
    member_id   INTEGER NOT NULL REFERENCES members (id),
    staff_id    INTEGER REFERENCES staff (id),
    loaned_on   TEXT NOT NULL,
    due_on      TEXT NOT NULL,
    returned_on TEXT
);

CREATE TABLE reviews (
    id        INTEGER PRIMARY KEY,
    book_id   INTEGER NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    member_id INTEGER NOT NULL REFERENCES members (id),
    rating    INTEGER NOT NULL CHECK (rating BETWEEN 1 AND 5),
    body      TEXT,
    written   TEXT NOT NULL
);

CREATE TABLE audit_log (
    id      INTEGER PRIMARY KEY,
    at      TEXT NOT NULL DEFAULT (datetime('now')),
    event   TEXT NOT NULL,
    details TEXT
);

CREATE INDEX loans_by_member ON loans (member_id, loaned_on);
CREATE INDEX loans_open ON loans (due_on) WHERE returned_on IS NULL;
CREATE INDEX books_by_category ON books (category_id);
CREATE INDEX reviews_by_book ON reviews (book_id, rating);

-- Data. Names are made by combining small word lists, so every run builds the same library.

INSERT INTO categories (id, name, parent_id) VALUES
    (1, 'Fiction', NULL), (2, 'Non-fiction', NULL), (3, 'Children', NULL),
    (4, 'Mystery', 1), (5, 'Science fiction', 1), (6, 'Fantasy', 1), (7, 'Romance', 1),
    (8, 'History', 2), (9, 'Science', 2), (10, 'Cooking', 2), (11, 'Travel', 2),
    (12, 'Picture books', 3), (13, 'Early readers', 3);

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 120)
INSERT INTO authors (id, name, country, born)
SELECT i,
       (SELECT value FROM json_each('["Ada","Bram","Clara","Dev","Elif","Farid","Greta","Hiro","Ines","Jonas","Kemi","Luca"]') WHERE key = i % 12)
       || ' ' ||
       (SELECT value FROM json_each('["Okafor","Lindqvist","Moreau","Tanaka","Silva","Novak","Haddad","Kowalski","Iyer","Byrne"]') WHERE key = (i * 7) % 10),
       (SELECT value FROM json_each('["Nigeria","Sweden","France","Japan","Brazil","Czechia","Lebanon","Poland","India","Ireland",null]') WHERE key = (i * 3) % 11),
       1930 + (i * 37) % 70
FROM n;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 800)
INSERT INTO books (id, isbn, title, category_id, published, pages, price, copies)
SELECT i,
       printf('978-%d-%05d-%03d', 1 + i % 9, (i * 7919) % 100000, i % 1000),
       (SELECT value FROM json_each('["The","A","Beyond the","Under the","Letters from the","Secrets of the","After the","The Last"]') WHERE key = i % 8)
       || ' ' ||
       (SELECT value FROM json_each('["Silent","Northern","Hidden","Copper","Endless","Winter","Paper","Glass","Burning","Quiet"]') WHERE key = (i * 3) % 10)
       || ' ' ||
       (SELECT value FROM json_each('["Harbour","Garden","Kingdom","River","Station","Archive","Orchard","Lighthouse","Map","Kitchen","Forest","Engine"]') WHERE key = (i * 7) % 12),
       4 + i % 10,
       1950 + (i * 13) % 75,
       CASE WHEN i % 25 = 0 THEN NULL ELSE 80 + (i * 37) % 700 END,
       round(4.99 + ((i * 53) % 3000) / 100.0, 2),
       1 + i % 4
FROM n;

INSERT INTO book_authors (book_id, author_id, role)
SELECT id, 1 + (id * 17) % 120, 'author' FROM books;
INSERT INTO book_authors (book_id, author_id, role)
SELECT id, 1 + (id * 29 + 5) % 120, CASE WHEN id % 2 THEN 'co-author' ELSE 'illustrator' END
FROM books WHERE id % 6 = 0 AND (id * 29 + 5) % 120 <> (id * 17) % 120;

INSERT INTO staff (id, name, manager_id, hired_on) VALUES
    (1, 'Mira Okafor', NULL, '2009-03-02'),
    (2, 'Tomas Novak', 1, '2012-06-18'), (3, 'Sana Iyer', 1, '2014-01-07'),
    (4, 'Owen Byrne', 2, '2017-09-11'), (5, 'Lea Moreau', 2, '2019-04-29'),
    (6, 'Kenji Tanaka', 3, '2021-02-15'), (7, 'Rosa Silva', 3, '2023-08-01');

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
INSERT INTO members (id, name, email, city, joined_on, active)
SELECT i,
       (SELECT value FROM json_each('["Noah","Amara","Yusuf","Freya","Mateo","Priya","Oskar","Zara","Liam","Nia","Arjun","Maya","Felix","Leila"]') WHERE key = i % 14)
       || ' ' ||
       (SELECT value FROM json_each('["Adeyemi","Berg","Costa","Dubois","Evans","Fischer","Garcia","Hansen","Ito","Jensen","Khan"]') WHERE key = (i * 5) % 11),
       CASE WHEN i % 17 = 0 THEN NULL ELSE printf('member%03d@example.com', i) END,
       (SELECT value FROM json_each('["Leeds","Lyon","Porto","Malmö","Osaka","Pune","Kraków","Cork","Lagos","Recife"]') WHERE key = (i * 3) % 10),
       date('2015-01-01', '+' || ((i * 97) % 3600) || ' days'),
       CASE WHEN i % 11 = 0 THEN 0 ELSE 1 END
FROM n;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4000)
INSERT INTO loans (id, book_id, member_id, staff_id, loaned_on, due_on, returned_on)
SELECT i, 1 + (i * 131) % 800, 1 + (i * 173) % 500, 1 + i % 7,
       date('2024-01-01', '+' || (i * 7 / 40) || ' days'),
       date('2024-01-01', '+' || (i * 7 / 40 + 21) || ' days'),
       CASE WHEN i > 3850 OR i % 37 = 0 THEN NULL
            ELSE date('2024-01-01', '+' || (i * 7 / 40 + 3 + i % 30) || ' days') END
FROM n;

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500)
INSERT INTO reviews (id, book_id, member_id, rating, body, written)
SELECT i, 1 + (i * 211) % 800, 1 + (i * 89) % 500, 1 + (i * 7) % 5,
       CASE WHEN i % 4 = 0 THEN NULL ELSE
       (SELECT value FROM json_each('["Couldn''t put it down.","Slow start, strong ending.","Not for me.","Beautifully written.","Read it twice!","The middle drags.","Perfect for a rainy weekend."]') WHERE key = i % 7) END,
       date('2024-02-01', '+' || (i * 5 / 11) || ' days')
FROM n;

-- Views

CREATE VIEW overdue_loans AS
SELECT l.id AS loan_id, m.name AS member, m.email, b.title, l.loaned_on, l.due_on,
       CAST(julianday('2026-11-28') - julianday(l.due_on) AS INTEGER) AS days_late
FROM loans l
JOIN members m ON m.id = l.member_id
JOIN books b ON b.id = l.book_id
WHERE l.returned_on IS NULL AND l.due_on < '2026-11-28';

CREATE VIEW book_ratings AS
SELECT b.id, b.title, c.name AS category, count(r.id) AS reviews,
       round(avg(r.rating), 2) AS average_rating
FROM books b
JOIN categories c ON c.id = b.category_id
LEFT JOIN reviews r ON r.book_id = b.id
GROUP BY b.id;

CREATE VIEW popular_authors AS
SELECT a.id, a.name, a.country, count(l.id) AS loans
FROM authors a
JOIN book_authors ba ON ba.author_id = a.id
JOIN loans l ON l.book_id = ba.book_id
GROUP BY a.id
ORDER BY loans DESC;

-- Triggers (created after the data, so loading it isn't logged)

CREATE TRIGGER log_new_loan AFTER INSERT ON loans
BEGIN
    INSERT INTO audit_log (event, details)
    VALUES ('loan', 'book ' || NEW.book_id || ' to member ' || NEW.member_id);
END;

CREATE TRIGGER log_return AFTER UPDATE OF returned_on ON loans
WHEN OLD.returned_on IS NULL AND NEW.returned_on IS NOT NULL
BEGIN
    INSERT INTO audit_log (event, details) VALUES ('return', 'loan ' || NEW.id);
END;
