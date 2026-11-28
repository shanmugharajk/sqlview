-- A small shop, built to exercise sqlview: two schemas, composite keys, views,
-- a materialized view, triggers, functions, sequences, an enum, and a table
-- with nearly every built-in type.

CREATE SCHEMA sales;

CREATE TYPE sales.order_status AS ENUM ('pending', 'paid', 'shipped', 'refunded');

CREATE TABLE public.customers (
    id          bigserial PRIMARY KEY,
    name        text NOT NULL,
    email       text UNIQUE,
    country     text,
    joined_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE public.products (
    sku         text PRIMARY KEY,
    title       text NOT NULL,
    price       numeric(10, 2) NOT NULL CHECK (price >= 0),
    tags        text[] NOT NULL DEFAULT '{}'
);

CREATE SEQUENCE sales.invoice_numbers START 1000;

CREATE TABLE sales.orders (
    id          bigserial PRIMARY KEY,
    customer_id bigint NOT NULL REFERENCES public.customers (id),
    status      sales.order_status NOT NULL DEFAULT 'pending',
    invoice     bigint NOT NULL DEFAULT nextval('sales.invoice_numbers'),
    placed_at   timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE sales.order_lines (
    order_id    bigint NOT NULL REFERENCES sales.orders (id) ON DELETE CASCADE,
    line_no     int NOT NULL,
    sku         text NOT NULL REFERENCES public.products (sku),
    quantity    int NOT NULL CHECK (quantity > 0),
    unit_price  numeric(10, 2) NOT NULL,
    PRIMARY KEY (order_id, line_no)
);

-- A composite foreign key, for join completion.
CREATE TABLE sales.line_notes (
    order_id    bigint NOT NULL,
    line_no     int NOT NULL,
    note        text NOT NULL,
    FOREIGN KEY (order_id, line_no) REFERENCES sales.order_lines (order_id, line_no)
);

CREATE INDEX orders_customer ON sales.orders (customer_id);
CREATE INDEX orders_recent ON sales.orders (placed_at DESC) WHERE status <> 'refunded';

CREATE FUNCTION sales.touch_updated_at() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.updated_at := now();
    RETURN NEW;
END;
$$;

CREATE TRIGGER orders_touch BEFORE UPDATE ON sales.orders
    FOR EACH ROW EXECUTE FUNCTION sales.touch_updated_at();

-- Two overloads, so definitions must be looked up by oid, not name.
CREATE FUNCTION sales.order_total(order_id bigint) RETURNS numeric LANGUAGE sql STABLE AS $$
    SELECT coalesce(sum(quantity * unit_price), 0) FROM sales.order_lines l WHERE l.order_id = $1
$$;
CREATE FUNCTION sales.order_total(order_id bigint, with_tax boolean) RETURNS numeric
    LANGUAGE sql STABLE
    BEGIN ATOMIC
        SELECT sales.order_total(order_id) * CASE WHEN with_tax THEN 1.2 ELSE 1 END;
    END;

CREATE VIEW sales.open_orders AS
    SELECT o.id, c.name AS customer, o.status, o.placed_at
    FROM sales.orders o JOIN public.customers c ON c.id = o.customer_id
    WHERE o.status IN ('pending', 'paid');

CREATE MATERIALIZED VIEW sales.revenue_by_country AS
    SELECT c.country, sum(l.quantity * l.unit_price) AS revenue
    FROM sales.order_lines l
    JOIN sales.orders o ON o.id = l.order_id
    JOIN public.customers c ON c.id = o.customer_id
    GROUP BY c.country;

-- One column of nearly every built-in type, for rendering and editing.
CREATE TABLE public.every_type (
    id              serial PRIMARY KEY,
    a_bool          boolean,
    a_smallint      smallint,
    a_int           integer,
    a_bigint        bigint,
    a_numeric       numeric,
    a_real          real,
    a_double        double precision,
    a_money         money,
    a_text          text,
    a_varchar       varchar(20),
    a_char          char(3),
    a_bytea         bytea,
    a_date          date,
    a_time          time,
    a_timetz        timetz,
    a_timestamp     timestamp,
    a_timestamptz   timestamptz,
    a_interval      interval,
    a_uuid          uuid,
    a_json          json,
    a_jsonb         jsonb,
    a_xml           xml,
    an_inet         inet,
    a_cidr          cidr,
    a_macaddr       macaddr,
    a_point         point,
    a_int_range     int4range,
    a_ts_range      tstzrange,
    an_int_array    integer[],
    a_text_array    text[],
    an_enum         sales.order_status,
    a_bit           bit(4),
    a_tsvector      tsvector,
    an_oid          oid
);

INSERT INTO public.customers (name, email, country, joined_at)
SELECT 'Customer ' || i, 'customer' || i || '@example.com',
       (ARRAY['India', 'Germany', 'Brazil', NULL])[1 + i % 4],
       timestamptz '2024-01-01' + i * interval '9 days'
FROM generate_series(1, 60) AS i;

INSERT INTO public.products (sku, title, price, tags) VALUES
    ('MUG-01', 'Mug', 12.50, '{kitchen}'),
    ('TEE-02', 'T-shirt', 24.00, '{apparel,cotton}'),
    ('BAG-03', 'Tote bag', 18.75, '{}');

INSERT INTO sales.orders (customer_id, status, placed_at)
SELECT 1 + i % 60, (enum_range(NULL::sales.order_status))[1 + i % 4],
       timestamptz '2025-01-01' + i * interval '1 day'
FROM generate_series(1, 200) AS i;

INSERT INTO sales.order_lines (order_id, line_no, sku, quantity, unit_price)
SELECT o.id, n, (ARRAY['MUG-01', 'TEE-02', 'BAG-03'])[1 + (o.id + n) % 3], 1 + n, 10 + n * 2.5
FROM sales.orders o, generate_series(1, 2) AS n;

REFRESH MATERIALIZED VIEW sales.revenue_by_country;

INSERT INTO public.every_type (
    a_bool, a_smallint, a_int, a_bigint, a_numeric, a_real, a_double, a_money, a_text,
    a_varchar, a_char, a_bytea, a_date, a_time, a_timetz, a_timestamp, a_timestamptz,
    a_interval, a_uuid, a_json, a_jsonb, a_xml, an_inet, a_cidr, a_macaddr, a_point,
    a_int_range, a_ts_range, an_int_array, a_text_array, an_enum, a_bit, a_tsvector, an_oid
) VALUES (
    true, 32767, 2147483647, 9223372036854775807, 12345678901234567890.123456789, 1.5, 0.1,
    '$1,234.56', 'héllo, wörld', 'varchar', 'abc', '\xdeadbeef', '2026-11-27', '13:45:00',
    '13:45:00+05:30', '2026-11-27 13:45:00', '2026-11-27 13:45:00+00', '1 year 2 mons 3 days 04:05:06',
    'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', '{"a": [1, 2]}', '{"b": {"c": true}}', '<x>1</x>',
    '192.168.0.1/24', '10.0.0.0/8', '08:00:2b:01:02:03', '(1.5,2.5)', '[1,10)',
    '[2026-01-01,2026-12-31)', '{1,2,3}', '{"a","b c"}', 'paid', B'1010', 'quick brown fox', 42
), (
    NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
    NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL,
    NULL, NULL, NULL, NULL
);
