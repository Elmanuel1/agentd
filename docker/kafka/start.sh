#!/bin/sh
# A single-node Kafka (KRaft) on localhost:9092 for CI and local tests, with
# topics created on first write, but the session events' topic: its records
# carry a whole event, up to 72 MiB, and are kept an hour.
set -eu
docker run -d --name kafka -p 9092:9092 apache/kafka:3.9.1 >/dev/null
topics="docker exec kafka /opt/kafka/bin/kafka-topics.sh --bootstrap-server localhost:9092"
for _ in $(seq 1 60); do
  if $topics --list >/dev/null 2>&1; then
    $topics --create --if-not-exists --topic agentd.public.session_events \
      --config max.message.bytes=75497472 --config retention.ms=3600000 >/dev/null
    exit 0
  fi
  sleep 2
done
docker logs kafka | tail -20
exit 1
