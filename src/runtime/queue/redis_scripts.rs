//! The Lua scripts the `redis` driver runs. Each one is a single atomic state change.

pub const PROMOTE: &str = r#"
            local ids = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, 200)
            for _, id in ipairs(ids) do
                redis.call('ZREM', KEYS[1], id)
                local e = redis.call('XADD', KEYS[2], '*', 'id', id)
                redis.call('HSET', ARGV[2] .. id, 'entry', e)
            end
            return #ids
            "#;

pub const START: &str = r#"
            -- KEYS: job, stream, stats, failed ; ARGV: token, lease_ms (-1: the job timeout + 30 s), now, group, entry, id, expect
            if redis.call('EXISTS', KEYS[1]) == 0 then
                redis.call('XACK', KEYS[2], ARGV[4], ARGV[5]); redis.call('XDEL', KEYS[2], ARGV[5])
                return false
            end
            if ARGV[7] ~= '' and redis.call('HGET', KEYS[1], 'reservation') ~= ARGV[7] then
                return false
            end
            local attempts = redis.call('HINCRBY', KEYS[1], 'attempts', 1)
            local tries = tonumber(redis.call('HGET', KEYS[1], 'tries'))
            local was = redis.call('HGET', KEYS[1], 'status')
            if attempts > tries then
                redis.call('XACK', KEYS[2], ARGV[4], ARGV[5]); redis.call('XDEL', KEYS[2], ARGV[5])
                redis.call('HSET', KEYS[1], 'status', 'failed', 'finished_at', ARGV[3],
                    'last_error', 'lease expired on the last attempt')
                redis.call('HDEL', KEYS[1], 'reservation', 'lease_until', 'entry')
                redis.call('ZADD', KEYS[4], ARGV[3], ARGV[6])
                redis.call('HINCRBY', KEYS[3], was == 'running' and 'running' or 'pending', -1)
                return false
            end
            local lease = tonumber(ARGV[2])
            if lease < 0 then lease = (tonumber(redis.call('HGET', KEYS[1], 'timeout')) + 30) * 1000 end
            redis.call('HSET', KEYS[1], 'status', 'running', 'reservation', ARGV[1],
                'lease_until', tonumber(ARGV[3]) + lease, 'started_at', ARGV[3], 'entry', ARGV[5])
            if was ~= 'running' then
                redis.call('HINCRBY', KEYS[3], 'pending', -1); redis.call('HINCRBY', KEYS[3], 'running', 1)
            end
            return {redis.call('HGET', KEYS[1], 'data'), attempts}
            "#;

pub const PUSH: &str = r#"
            -- KEYS: job, stream, delayed, stats, queues ; ARGV: id, data, available, now, queue, name, tries, timeout
            redis.call('HSET', KEYS[1], 'data', ARGV[2], 'queue', ARGV[5], 'name', ARGV[6],
                'status', 'pending', 'attempts', 0, 'tries', ARGV[7], 'created_at', ARGV[4], 'timeout', ARGV[8])
            if tonumber(ARGV[3]) <= tonumber(ARGV[4]) then
                local e = redis.call('XADD', KEYS[2], '*', 'id', ARGV[1])
                redis.call('HSET', KEYS[1], 'entry', e)
            else
                redis.call('ZADD', KEYS[3], ARGV[3], ARGV[1])
            end
            redis.call('HINCRBY', KEYS[4], 'pending', 1)
            redis.call('SADD', KEYS[5], ARGV[5])
            return 1
            "#;

pub const ACK: &str = r#"
            -- KEYS: job, stream, stats, done ; ARGV: token, now, result, group, id, ttl
            if redis.call('HGET', KEYS[1], 'reservation') ~= ARGV[1] then return 0 end
            local entry = redis.call('HGET', KEYS[1], 'entry')
            redis.call('XACK', KEYS[2], ARGV[4], entry); redis.call('XDEL', KEYS[2], entry)
            redis.call('HSET', KEYS[1], 'status', 'done', 'finished_at', ARGV[2])
            if ARGV[3] ~= '' then redis.call('HSET', KEYS[1], 'result', ARGV[3]) end
            redis.call('HDEL', KEYS[1], 'reservation', 'lease_until', 'entry', 'last_error')
            redis.call('ZADD', KEYS[4], ARGV[2], ARGV[5])
            redis.call('HINCRBY', KEYS[3], 'running', -1)
            redis.call('EXPIRE', KEYS[1], ARGV[6])
            return 1
            "#;

pub const FAIL: &str = r#"
            -- KEYS: job, stream, stats, failed ; ARGV: token, now, error, group, id, ttl
            if redis.call('HGET', KEYS[1], 'reservation') ~= ARGV[1] then return 0 end
            local entry = redis.call('HGET', KEYS[1], 'entry')
            redis.call('XACK', KEYS[2], ARGV[4], entry); redis.call('XDEL', KEYS[2], entry)
            redis.call('HSET', KEYS[1], 'status', 'failed', 'finished_at', ARGV[2], 'last_error', ARGV[3])
            redis.call('HDEL', KEYS[1], 'reservation', 'lease_until', 'entry')
            redis.call('ZADD', KEYS[4], ARGV[2], ARGV[5])
            redis.call('HINCRBY', KEYS[3], 'running', -1)
            redis.call('EXPIRE', KEYS[1], ARGV[6])
            return 1
            "#;

pub const RELEASE: &str = r#"
            -- KEYS: job, stream, stats, delayed ; ARGV: token, available, error, group, id, uncount
            if redis.call('HGET', KEYS[1], 'reservation') ~= ARGV[1] then return 0 end
            local entry = redis.call('HGET', KEYS[1], 'entry')
            redis.call('XACK', KEYS[2], ARGV[4], entry); redis.call('XDEL', KEYS[2], entry)
            if ARGV[6] == '1' then redis.call('HINCRBY', KEYS[1], 'attempts', -1) end
            redis.call('HSET', KEYS[1], 'status', 'pending', 'last_error', ARGV[3])
            redis.call('HDEL', KEYS[1], 'reservation', 'lease_until', 'entry')
            redis.call('ZADD', KEYS[4], ARGV[2], ARGV[5])
            redis.call('HINCRBY', KEYS[3], 'running', -1)
            redis.call('HINCRBY', KEYS[3], 'pending', 1)
            return 1
            "#;
