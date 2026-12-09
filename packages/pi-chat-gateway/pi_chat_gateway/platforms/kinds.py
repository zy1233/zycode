"""The chat platforms the gateway speaks to: what each needs, and how its adapter starts.

Each kind's SDK is an optional extra of the package (``pi-chat-gateway-py[feishu]``, ``[slack]``,
``[wecom]``), so an adapter module is imported only when a ``[[platforms]]`` entry of its kind is
configured.
"""

from __future__ import annotations

import importlib
from collections.abc import Mapping
from dataclasses import dataclass

from ..config import PlatformConfig
from .base import PlatformAdapter


@dataclass(frozen=True)
class Credential:
    key: str
    prompt: str
    secret: bool = True


@dataclass(frozen=True)
class Kind:
    type: str
    title: str
    extra: str  # the pip extra with the SDK
    module: str  # the adapter's module and class
    adapter: str
    credentials: tuple[Credential, ...]
    steps: str  # what to do on the platform's side, printed by ``zycode-chat setup``


class PlatformUnavailable(RuntimeError):
    """The adapter's SDK is not installed."""


FEISHU_STEPS = """\
On the Feishu / Lark developer console (an app of your tenant):
  1. Add the Bot capability.
  2. Permissions (app scopes; the console's batch import takes them as a list):
     im:message.p2p_msg:readonly, im:message.group_at_msg:readonly, im:message:send_as_bot,
     im:message.reactions:write_only, im:resource, and cardkit:card:write (streaming cards;
     without it the gateway posts plain cards). The names are Feishu's; Lark's may differ.
  3. Events and callbacks: choose "receive events through a long connection"; subscribe to
     im.message.receive_v1, and add the callback card.action.trigger (long connection too).
     Run `zycode-chat run` while you save, so the console can see the connection.
  4. Publish a version of the app and have it approved in your tenant.
Then: `zycode-chat pair`, and send the code to the bot in a direct chat."""

SLACK_STEPS = """\
On https://api.slack.com/apps:
  1. Create New App > From a manifest, pick the workspace, and paste the manifest of the
     package README (Socket Mode, interactivity, the bot scopes app_mentions:read, chat:write,
     commands, im:history, im:write, reactions:write and files:read, the events app_mention
     and message.im, and one slash command for each gateway command: /zycode-new,
     /zycode-status and so on). Install the app to the workspace.
  2. Basic Information > App-Level Tokens: generate one with the scope connections:write
     (xapp-...). OAuth & Permissions: the Bot User OAuth Token (xoxb-...).
  3. Direct-message the app (App Home > Messages tab), and invite it to a channel that you
     list under [[channels]].
Then: `zycode-chat pair`, and send the code to the app in a direct message. Slack reads a
message that starts with "/" as its own command, so send /zycode-pair CODE (or put a space
before it: " /pair CODE"). Later, in a direct message, type "/" to see the commands of the app."""

WECOM_STEPS = """\
In the WeCom (企业微信) admin console:
  1. Create a smart bot (智能机器人) in API mode and choose the long connection
     (长连接). Copy its Bot ID and Secret.
  2. Set who can use it (可见范围), and add it to a group if you list one under
     [[channels]]. One bot keeps one long connection: run one gateway per bot.
  3. Send the bot a message first: it can only write to a chat that wrote to it.
Then: `zycode-chat pair`, and send the code to the bot in a direct chat."""

KINDS: Mapping[str, Kind] = {
    "feishu": Kind(
        type="feishu",
        title="Feishu / Lark",
        extra="feishu",
        module="pi_chat_gateway.platforms.feishu",
        adapter="FeishuAdapter",
        credentials=(
            Credential("app_id", "App ID (cli_...)", secret=False),
            Credential("app_secret", "App Secret"),
        ),
        steps=FEISHU_STEPS,
    ),
    "slack": Kind(
        type="slack",
        title="Slack",
        extra="slack",
        module="pi_chat_gateway.platforms.slack",
        adapter="SlackAdapter",
        credentials=(
            Credential("bot_token", "Bot User OAuth Token (xoxb-...)"),
            Credential("app_token", "App-Level Token (xapp-...)"),
        ),
        steps=SLACK_STEPS,
    ),
    "wecom": Kind(
        type="wecom",
        title="WeCom (企业微信)",
        extra="wecom",
        module="pi_chat_gateway.platforms.wecom",
        adapter="WeComAdapter",
        credentials=(
            Credential("bot_id", "Bot ID", secret=False),
            Credential("secret", "Secret"),
        ),
        steps=WECOM_STEPS,
    ),
}


def make_adapter(platform: PlatformConfig, credentials: Mapping[str, str]) -> PlatformAdapter:
    kind = KINDS[platform.type]
    try:
        module = importlib.import_module(kind.module)
    except ImportError as exc:
        raise PlatformUnavailable(
            f"the {kind.title} adapter needs its SDK ({exc.name or exc}): "
            f"pip install 'pi-chat-gateway-py[{kind.extra}]'"
        ) from exc
    return getattr(module, kind.adapter)(platform, credentials)


async def check(adapter: PlatformAdapter) -> str:
    """Who the bot is, if the adapter can tell without disturbing a running gateway."""
    probe = getattr(adapter, "check", None)
    return await probe() if probe is not None else ""
