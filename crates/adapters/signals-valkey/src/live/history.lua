-- A session's live entries (KEYS[1]) from number ARGV[2] on, while its meta
-- (KEYS[2]) still names epoch ARGV[1]: each entry's id, then its item.
-- False once the key started another epoch.
if redis.call('HGET', KEYS[2], 'epoch') ~= ARGV[1] then
  return false
end
local out = {}
for _, entry in ipairs(redis.call('XRANGE', KEYS[1], '0-' .. ARGV[2], '+')) do
  table.insert(out, entry[1])
  table.insert(out, entry[2][2])
end
return out
