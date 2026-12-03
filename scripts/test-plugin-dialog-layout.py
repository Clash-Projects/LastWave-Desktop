"""Measure the actual detail component in the native Linux WebKitGTK engine."""
import json
import sys
from urllib.parse import urlencode

import gi
gi.require_version('Gtk', '3.0')
gi.require_version('WebKit2', '4.1')
from gi.repository import GLib, Gtk, WebKit2

scenarios = [
    dict(content='long', type='theme'),
    dict(content='long', type='theme', sharp='1', gallery='1'),
    dict(content='long', type='snippet'),
    dict(content='long', type='widget', zoom='1.25'),
    dict(content='short', type='widget'),
    dict(content='long', type='theme', small='1', zoom='1.25'),
]
failures = []
index = 0
window = Gtk.Window()
view = WebKit2.WebView()
window.add(view)
window.show_all()


def start():
    if index == len(scenarios):
        Gtk.main_quit()
        return False
    scenario = scenarios[index]
    window.resize(640 if 'small' in scenario else 1200, 480 if 'small' in scenario else 900)
    view.load_uri(sys.argv[1] + '?' + urlencode(scenario))
    return False


def title_changed(view, _param):
    global index
    title = view.get_title() or ''
    if not title.startswith('layout-result:'):
        return
    result = json.loads(title[len('layout-result:'):])
    scenario = scenarios[index]
    try:
        assert 'error' not in result, result
        assert result['open'] and result['readme'], result
        assert result['bodyHeight'] > 120, 'Collapsed content area'
        assert result['height'] <= result['viewport'] + 1, 'Dialog exceeds viewport'
        assert result['headerHeight'] >= 28, 'Header shrank'
        assert result['headerMoved'] < 1, 'Header scrolls with content'
        if scenario['content'] == 'long':
            assert result['scrollHeight'] > result['clientHeight'], 'Long content is not scrollable'
            assert result['scrollTop'] > 0, 'Cannot scroll to README end'
        print('PASS', scenario, json.dumps(result), flush=True)
    except AssertionError as error:
        failures.append((scenario, str(error)))
        print('FAIL', scenario, str(error), json.dumps(result), flush=True)
    index += 1
    GLib.idle_add(start)


def timeout():
    failures.append(('timeout', 'WebKit layout test did not finish'))
    Gtk.main_quit()
    return False


view.connect('notify::title', title_changed)
GLib.timeout_add_seconds(90, timeout)
GLib.idle_add(start)
print('WebKitGTK', WebKit2.get_major_version(), WebKit2.get_minor_version(), WebKit2.get_micro_version(), flush=True)
Gtk.main()
window.destroy()
sys.exit(1 if failures else 0)
