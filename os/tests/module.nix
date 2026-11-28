# VM test for services.homesystem: the units start sandboxed as separate users, and
# a client on the LAN logs in, uploads and downloads through the gateway, before
# and after identity restarts. Runs as part of `nix flake check` on Linux.
{ pkgs, self }:
pkgs.testers.runNixOSTest {
  name = "homesystem-module";

  nodes = {
    server = {
      imports = [ self.nixosModules.default ];
      services.homesystem = {
        enable = true;
        openFirewall = true;
      };
      virtualisation.memorySize = 1024;
    };

    client = { pkgs, ... }: {
      environment.systemPackages = [ pkgs.curl pkgs.jq ];
    };
  };

  testScript = ''
    import json
    import shlex

    API = "http://server/api/v1"
    PASSWORD = "correct-horse-battery-staple"

    def api(*args):
        return client.succeed("curl -fsS " + " ".join(shlex.quote(a) for a in args))

    def login():
        body = json.dumps({"username": "admin", "password": PASSWORD, "deviceName": "vm test"})
        res = json.loads(api("-X", "POST", f"{API}/auth/login", "-H", "content-type: application/json", "-d", body))
        return res["accessToken"]

    start_all()

    with subtest("units come up"):
        for unit in ["nats", "homesystem-identity", "homesystem-drive", "homesystem-gateway"]:
            server.wait_for_unit(f"{unit}.service")
        server.wait_for_open_port(80)

    with subtest("each service runs as its own user, sandboxed"):
        for svc in ["identity", "drive", "gateway"]:
            user = server.succeed(f"systemctl show -P User homesystem-{svc}").strip()
            assert user == f"hs-{svc}", f"homesystem-{svc} runs as {user!r}"
            # Log the exposure score; fail if it regresses past 5.0 ("medium").
            # --threshold is on systemd's internal 0-100 scale (shown as 0.0-10.0).
            server.succeed(f"systemd-analyze security --threshold=50 --no-pager homesystem-{svc}.service | tail -n 1")
        server.succeed("test -S /run/homesystem/identity/identity.sock")
        server.succeed("test -S /run/homesystem/drive/drive.sock")
        # Identity's database and signing key are private to it ...
        server.fail("runuser -u hs-drive -- ls /var/lib/homesystem/identity")
        server.fail("runuser -u hs-gateway -- ls /var/lib/homesystem/identity")
        # ... and so are the drive's files.
        server.fail("runuser -u hs-gateway -- ls /var/lib/homesystem/drive")
        # The published public keys are readable by the group.
        server.succeed("runuser -u hs-gateway -- cat /run/homesystem/identity/public.json")
        # Internal services have no network access beyond localhost.
        server.succeed("grep -q '^IPAddressDeny=any' /etc/systemd/system/homesystem-identity.service")

    with subtest("config is rendered to /etc/homesystem"):
        server.succeed("grep -q 'unix:/run/homesystem/drive/drive.sock' /etc/homesystem/gateway.toml")
        server.succeed("grep -q 'nats://127.0.0.1:4222' /etc/homesystem/drive.toml")

    with subtest("create the first admin with the CLI wrapper"):
        server.succeed(f"HS_PASSWORD={PASSWORD} hs-identity user add admin --role admin")
        server.succeed("stat -c %U /var/lib/homesystem/identity/identity.db | grep -qx hs-identity")

    with subtest("client reaches the web app and API over the LAN"):
        client.wait_for_unit("multi-user.target")
        client.succeed("curl -fsS http://server/ | grep -qi '<div id=\"root\"'")
        client.succeed("curl -fsS http://server/healthz")
        # Unauthenticated API calls are rejected by the gateway.
        client.fail(f"curl -fsS {API}/drive/home/entries")

    with subtest("login, upload and download through the gateway"):
        token = login()
        auth = f"authorization: Bearer {token}"
        client.succeed("echo 'hello from the vm test' > /tmp/hello.txt")
        api("-X", "PUT", "-H", auth, "--data-binary", "@/tmp/hello.txt", f"{API}/drive/home/content?path=/hello.txt")
        body = api("-H", auth, f"{API}/drive/home/content?path=/hello.txt")
        assert body == "hello from the vm test\n", repr(body)
        entries = json.loads(api("-H", auth, f"{API}/drive/home/entries"))
        assert any(e["name"] == "hello.txt" for e in entries["items"]), entries
        server.succeed("journalctl -u homesystem-drive | grep -q 'connected to the event bus'")

    with subtest("identity restarts without breaking the others"):
        server.succeed("systemctl restart homesystem-identity")
        server.wait_for_unit("homesystem-identity.service")
        token = login()
        api("-H", f"authorization: Bearer {token}", f"{API}/drive/home/entries")
  '';
}
