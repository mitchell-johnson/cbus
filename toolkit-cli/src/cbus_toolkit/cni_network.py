"""Plan and run the C-Gate half of CNI commissioning."""
import hashlib
import json
import secrets

from .cni_config import resolve_device
from .native import NativeDatabase, NativeProjects, _address, _project, _token


def register(operations):
    parser = operations.add_parser("commission-cni", help="Plan or create a network from a verified CNI2")
    parser.add_argument("project")
    parser.add_argument("address", type=int)
    parser.add_argument("name")
    parser.add_argument("--mac", required=True)
    parser.add_argument("--cni-bind", required=True, help="Local IPv4 address on the CNI LAN")
    parser.add_argument("--new-project", action="store_true", help="Create the project first")
    parser.add_argument("--scan", action="store_true", help="Open, discover units and inspect clocks and burdens")
    parser.add_argument("--apply", metavar="PLAN_ID", help="Apply the reviewed plan once")


def run(args, client_type, context, timeout):
    project = _project(args.project)
    address = f"//{project}/{_address(args.address)}"
    name = _token(args.name, "network name")
    device = resolve_device(args.cni_bind, args.mac)
    if device["active"] or device["variant"] not in (1, 2):
        raise ValueError("Commissioning requires an idle, supported CNI2")
    port = args.port or (20123 if args.tls else 20023)
    endpoint = f"{device['ip']}:{device['port']}"
    steps = ["new_project"] if args.new_project else []
    steps.extend(["create_network", "save_project"])
    if args.scan:
        steps.extend(["open", "discover", "clocks"])
    result = dict(network=address, name=name, endpoint=endpoint, device=device, steps=steps,
                  bind=args.cni_bind, host=args.host, port=port, tls=args.tls)
    token = hashlib.sha256(json.dumps(result, sort_keys=True).encode()).hexdigest()
    result.update(plan_id=token, complete=False, completed=[], automatic_replay=False)
    if args.apply is None:
        return result, 0
    if not args.apply.isascii() or not secrets.compare_digest(token, args.apply):
        raise ValueError("Commissioning plan changed. Inspect the network and CNI again")
    result["stage"] = "connect"
    try:
        with client_type(args.host, port, timeout=timeout, ssl_context=context) as client:
            from .clocks import NativeClocks
            from .networks import NativeNetworks
            client.cgate_timeout_explicit = args.cgate_timeout_explicit
            client.toolkit_timeouts = True
            projects = NativeProjects(client)
            networks = NativeNetworks(client)
            for step in steps:
                result["stage"] = step
                if step == "new_project":
                    projects.operation("new", project)
                elif step == "create_network":
                    NativeDatabase(client).create_network(project, args.address, name, "Cni", endpoint)
                elif step == "save_project":
                    projects.operation("save", project)
                elif step == "open":
                    reply = networks.open(address)
                    if reply.status != 200:
                        raise RuntimeError(reply.final)
                elif step == "discover":
                    result["units"] = networks.discover(address)["addresses"]
                elif step == "clocks":
                    report = NativeClocks(client).inspect(address)
                    result["clocks"] = report.as_dict()
                    if not report.complete:
                        raise RuntimeError("Incomplete clock and burden inspection")
                result["completed"].append(step)
    except (OSError, RuntimeError, ValueError, KeyboardInterrupt) as error:
        result.update(error=str(error) or "Interrupted",
                      recovery="Inspect the project, network definition and open state before resuming manually.")
        return result, 1
    result.update(stage="done", complete=True)
    return result, 0
