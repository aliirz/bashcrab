#!/usr/bin/env python3
"""Recover completed checkpoints: recover_trajectory.py run.traj.jsonl recovered.json"""
import json
from pathlib import Path
import sys

messages = []
document = None
with open(sys.argv[1], 'rb') as journal:
    for line in journal:
        if not line.endswith(b'\n'):
            break
        record = json.loads(line)
        if record['from'] > len(messages):
            raise ValueError('journal has a message gap')
        messages[record['from']:] = record['messages']
        document = {'info': record['info'], 'messages': messages, 'trajectory_format': record['trajectory_format']}
if document is None:
    raise ValueError('journal has no complete checkpoints')
Path(sys.argv[2]).write_text(json.dumps(document, indent=2, ensure_ascii=False))
