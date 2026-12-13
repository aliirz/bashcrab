#!/usr/bin/env python3
"""Issue #53: wrap/page single commands and explain unavoidable fallbacks."""
import json
from pathlib import Path
import tempfile
from cli_review_probe import Terminal, probe_binary
from cli_parity_probe import synthetic_env

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    thought_command = '\n'.join(f'echo ROW_{n}_END' for n in range(1, 9))
    cases = [
        (thought_command, 80, 20, True),
        (thought_command, 120, 40, True),
        ('echo ' + 'wide-' * 30 + 'TAIL_WIDE', 40, 16, True),
        ('\n'.join('echo line-' + str(n) for n in range(8)) + '\necho TAIL_MULTI', 80, 16, True),
        ('echo\t' + '界' * 70 + 'TAIL_UNICODE', 40, 13, True),
        ('echo fallback', 20, 8, False),
        (['echo first batch action', 'echo second batch action'], 80, 24, False),
    ]
    for command, width, height, card in cases:
        config = root / 'config.yaml'; output = root / 'trajectory.json'
        finish = 'echo COMPLETE_TASK_AND_SUBMIT_FINAL_OUTPUT; echo done'
        config.write_text(json.dumps({
            'agent': {'system_template': 'Synthetic fixture', 'instance_template': '{{task}}', 'cost_limit': 0, 'confirm_exit': False},
            'model': {'model_class': 'deterministic', 'model_name': 'fixture', 'outputs': [
                {'content': 'Synthetic thought', 'extra': {'actions': [{'command': action} for action in (cmd if isinstance(cmd, list) else [cmd])]}} for cmd in (command, finish)]},
        }))
        child = Terminal([probe_binary(), '--tui', '-t', 'command probe', '-c', str(config), '-o', str(output)], synthetic_env(root), rows=height, columns=width)
        try:
            child.wait('pending command' if card else 'using the line prompt')
            if card:
                child.wait('PgUp/PgDn')
                if command == thought_command:
                    for first in (1, 3, 5, 7):
                        child.wait(f'ROW_{first}_END')
                        child.wait(f'ROW_{first + 1}_END')
                        if first < 7:
                            child.send(b'\x1b[6~')
                else:
                    child.send(b'\x1b[6~' * 20)
                    child.wait('TAIL_')
                assert b'Execute 1 action(s)?' not in child.output, child.output
            else:
                child.wait('Enter to confirm')
                reason = b'multiple commands' if isinstance(command, list) else b'terminal too small'
                assert reason in child.output
            previous = len(child.output)
            child.send(b'do not run\r')
            next_card = card or isinstance(command, list)
            child.wait('pending command' if next_card else 'Enter to confirm', since=previous)
            child.send(b'\r')
            child.done()
            data = json.loads(output.read_text())
            expected = command if isinstance(command, list) else [command]
            assert [a['command'].encode() for a in data['messages'][2]['extra']['actions']] == [cmd.encode() for cmd in expected]
            assert any(m.get('extra', {}).get('interrupt_type') == 'UserRejection' and m['content'].endswith('do not run') for m in data['messages']), data['messages']
            child.assert_restored()
            print(f'PASS {width}x{height}: card={card}, original command bytes and rejection preserved')
        finally: child.close()
