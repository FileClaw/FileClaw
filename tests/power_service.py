"""Private session-bus stand-in for the desktop idle sleep inhibitor."""
import pathlib
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

INTERFACE = "org.freedesktop.PowerManagement.Inhibit"
runtime = pathlib.Path.home()


class Power(dbus.service.Object):
    cookie = 0

    @dbus.service.method(INTERFACE, in_signature="ss", out_signature="u")
    def Inhibit(self, app, reason):
        assert app and reason
        self.cookie += 1
        (runtime / str(self.cookie)).touch()
        return self.cookie

    @dbus.service.method(INTERFACE, in_signature="u", out_signature="")
    def UnInhibit(self, cookie):
        (runtime / str(cookie)).unlink()
        (runtime / "released").touch()


DBusGMainLoop(set_as_default=True)
name = dbus.service.BusName("org.freedesktop.PowerManagement", bus=dbus.SessionBus())
service = Power(name, "/org/freedesktop/PowerManagement/Inhibit")
(runtime / "ready").touch()
GLib.MainLoop().run()
