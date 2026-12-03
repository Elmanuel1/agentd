-- Append ARGV[4..] to a session's live stream (KEYS[1]) and number them after
-- the latest in its meta hash (KEYS[2]). No meta means a new key: ARGV[1]
-- starts its epoch. Keeps about ARGV[3] entries; both keys expire ARGV[2] ms
-- after the last append. Returns the epoch and the last number.
local epoch = redis.call('HGET', KEYS[2], 'epoch')
if not epoch then
  epoch = ARGV[1]
  redis.call('DEL', KEYS[1])
  redis.call('HSET', KEYS[2], 'epoch', epoch, 'top', 0)
end
local top = tonumber(redis.call('HGET', KEYS[2], 'top'))
for i = 4, #ARGV do
  top = top + 1
  redis.call('XADD', KEYS[1], 'MAXLEN', '~', ARGV[3], '0-' .. top, 'item', ARGV[i])
end
redis.call('HSET', KEYS[2], 'top', top)
redis.call('PEXPIRE', KEYS[1], ARGV[2])
redis.call('PEXPIRE', KEYS[2], ARGV[2])
return {epoch, top}
