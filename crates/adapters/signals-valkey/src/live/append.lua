-- Append items to a session's live stream (KEYS[1]) and number them after
-- the latest in its meta hash (KEYS[2]). ARGV[4..] are pairs: what an item is
-- known as, then the item. An item already known (KEYS[3], its number by
-- what it is known as) keeps its number and is not stored again, so a
-- redelivered change is stored once. No meta means a new key: ARGV[1] starts
-- its epoch. Keeps about ARGV[3] entries and as many known items; the keys
-- expire ARGV[2] ms after the last append. Returns the epoch and each item's number.
local epoch = redis.call('HGET', KEYS[2], 'epoch')
if not epoch then
  epoch = ARGV[1]
  redis.call('DEL', KEYS[1], KEYS[3])
  redis.call('HSET', KEYS[2], 'epoch', epoch, 'top', 0)
end
local top = tonumber(redis.call('HGET', KEYS[2], 'top'))
local numbers = {}
for i = 4, #ARGV, 2 do
  local known = redis.call('ZSCORE', KEYS[3], ARGV[i])
  if known then
    table.insert(numbers, tonumber(known))
  else
    top = top + 1
    redis.call('XADD', KEYS[1], 'MAXLEN', '~', ARGV[3], '0-' .. top, 'item', ARGV[i + 1])
    redis.call('ZADD', KEYS[3], top, ARGV[i])
    table.insert(numbers, top)
  end
end
redis.call('ZREMRANGEBYRANK', KEYS[3], 0, -(tonumber(ARGV[3]) + 1))
redis.call('HSET', KEYS[2], 'top', top)
for k = 1, 3 do
  redis.call('PEXPIRE', KEYS[k], ARGV[2])
end
return {epoch, numbers}
