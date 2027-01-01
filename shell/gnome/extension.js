// Runs inside GNOME Shell, so the icon needs no process of its own. All logic
// is in the hidedgpu command; this only shows its answer and runs it.
import Gio from 'gi://Gio';
import GObject from 'gi://GObject';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {QuickToggle, SystemIndicator} from 'resource:///org/gnome/shell/ui/quickSettings.js';

const COMMAND = '@BINDIR@/hidedgpu';

function run(args, cancellable) {
    return new Promise((resolve, reject) => {
        const process = Gio.Subprocess.new([COMMAND, ...args],
            Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE);
        process.communicate_utf8_async(null, cancellable, (source, result) => {
            try {
                const [, stdout, stderr] = source.communicate_utf8_finish(result);
                resolve({ok: source.get_successful(), stdout: stdout.trim(), stderr: stderr.trim()});
            } catch (e) {
                reject(e);
            }
        });
    });
}

function isCancelled(e) {
    return e.matches?.(Gio.IOErrorEnum, Gio.IOErrorEnum.CANCELLED) ?? false;
}

const Indicator = GObject.registerClass(
class HidedgpuIndicator extends SystemIndicator {
    _init() {
        super._init();
        this._cancellable = new Gio.Cancellable();
        this._available = false;
        this._icon = this._addIndicator();
        this._toggle = new QuickToggle({title: 'NVIDIA GPU', toggleMode: false});
        this._toggle.connect('clicked', () => this._onClicked());
        this.quickSettingsItems.push(this._toggle);

        this._monitor = Gio.File.new_for_path('/run/hidedgpu')
            .monitor_directory(Gio.FileMonitorFlags.NONE, null);
        this._monitor.connect('changed', (_monitor, file) => {
            if (file.get_basename() === 'hidden')
                this._refresh();
        });
        this._refresh();
    }

    async _refresh() {
        try {
            const {stdout} = await run(['status', '--json'], this._cancellable);
            const gpu = JSON.parse(stdout);
            this._available = gpu.class === 'available';
            this._icon.icon_name = gpu.icon;
            this._toggle.set({
                iconName: gpu.icon,
                checked: this._available,
                subtitle: gpu.class.charAt(0).toUpperCase() + gpu.class.slice(1),
            });
        } catch (e) {
            if (!isCancelled(e))
                console.error(`hidedgpu: ${e.message}`);
        }
    }

    async _onClicked() {
        this._toggle.reactive = false;
        try {
            const {ok, stdout, stderr} =
                await run([this._available ? 'hide' : 'restore'], this._cancellable);
            Main.notify('NVIDIA GPU', ok ? stdout : stderr);
        } catch (e) {
            if (isCancelled(e))
                return;
            Main.notify('NVIDIA GPU', e.message);
        }
        this._toggle.reactive = true;
        this._refresh();
    }

    destroy() {
        // Stops listening only. An operation that is running completes.
        this._cancellable.cancel();
        this._monitor.cancel();
        this.quickSettingsItems.forEach(item => item.destroy());
        super.destroy();
    }
});

export default class HidedgpuExtension extends Extension {
    enable() {
        this._indicator = new Indicator();
        Main.panel.statusArea.quickSettings.addExternalIndicator(this._indicator);
    }

    disable() {
        this._indicator.destroy();
        this._indicator = null;
    }
}
