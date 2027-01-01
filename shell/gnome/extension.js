// Runs inside GNOME Shell, so the icon needs no process of its own. All logic
// is in the hidedgpu command; this only shows its answer and runs it.
import Gio from 'gi://Gio';
import GObject from 'gi://GObject';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';
import {QuickToggle, SystemIndicator} from 'resource:///org/gnome/shell/ui/quickSettings.js';

const COMMAND = '@BINDIR@/hidedgpu';
// Nothing was changed, because programs are using the GPU.
const IN_USE = 6;

function run(args, cancellable) {
    return new Promise((resolve, reject) => {
        const process = Gio.Subprocess.new([COMMAND, ...args],
            Gio.SubprocessFlags.STDOUT_PIPE | Gio.SubprocessFlags.STDERR_PIPE);
        process.communicate_utf8_async(null, cancellable, (source, result) => {
            try {
                const [, stdout, stderr] = source.communicate_utf8_finish(result);
                resolve({
                    code: source.get_if_exited() ? source.get_exit_status() : -1,
                    stdout: stdout.trim(),
                    stderr: stderr.trim(),
                });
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
        this._notification = null;
        this._warning = null;
        this._icon = this._addIndicator();
        this._toggle = new QuickToggle({title: 'NVIDIA GPU', toggleMode: false});
        this._toggle.connect('clicked', () => this._run(this._available ? 'hide' : 'restore'));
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
            // The offer to hide it anyway is pointless once it is hidden.
            if (gpu.class !== 'available')
                this._warning?.destroy();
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

    async _run(...args) {
        this._toggle.reactive = false;
        this._notification?.destroy();
        try {
            const {code, stdout, stderr} = await run(args, this._cancellable);
            this._notify(code === 0 ? stdout : stderr, code === IN_USE);
        } catch (e) {
            if (isCancelled(e))
                return;
            this._notify(e.message, false);
        }
        this._toggle.reactive = true;
        this._refresh();
    }

    _notify(text, offerForce) {
        // Banners show everything on one line.
        const body = text.replace('\n- ', ' ').replaceAll('\n- ', offerForce ? ', ' : ' ');
        const source = new MessageTray.Source({title: 'NVIDIA GPU', iconName: this._icon.icon_name});
        Main.messageTray.add(source);
        const notification = new MessageTray.Notification({
            source,
            title: offerForce ? 'The GPU is in use' : 'NVIDIA GPU',
            body,
        });
        this._notification = notification;
        notification.connect('destroy', () => {
            if (this._notification === notification)
                this._notification = null;
            if (this._warning === notification)
                this._warning = null;
        });
        if (offerForce) {
            this._warning = notification;
            // Stays on the screen, and shows its button.
            notification.urgency = MessageTray.Urgency.CRITICAL;
            notification.addAction('Hide Anyway', () => this._run('hide', '--force'));
        }
        source.addNotification(notification);
    }

    destroy() {
        // Stops listening only. An operation that is running completes.
        this._cancellable.cancel();
        this._monitor.cancel();
        this._notification?.destroy();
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
