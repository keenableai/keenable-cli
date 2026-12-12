"""Print a freshly signed Standard Webhooks delivery for scenario S5.

Run it right before the verify step: the verifier rejects timestamps more than
5 minutes old. The secret is a throwaway local one, never a monitor's.
"""

import base64
import hashlib
import hmac
import json
import os
import time
import uuid

key = os.urandom(24)
secret = "whsec_" + base64.b64encode(key).decode()
webhook_id = "msg_" + uuid.uuid4().hex
timestamp = str(int(time.time()))
body = json.dumps(
    {
        "id": webhook_id,
        "type": "monitor.delivered",
        "created_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "metadata": {},
        "data": {
            "monitor_id": "mon_docs_qa_fixture",
            "delivery": {
                "id": "dlv_1",
                "delivered_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                "results": [
                    {
                        "id": "hit_0123456789abcdef",
                        "url": "https://example.com/",
                        "title": "Example",
                        "snippet": "Example snippet.",
                        "matched_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                        "importance": "regular",
                        "duplicates": 0,
                    }
                ],
                "next_cursor": None,
                "next_url": None,
                "reason": None,
                "usage": {
                    "items": [
                        {
                            "sku": "monitors.delivery",
                            "quantity": 1,
                            "price": {"amount": 0.002, "amount_decimal": "0.002", "currency": "usd"},
                        }
                    ],
                    "total": {"amount": 0.002, "amount_decimal": "0.002", "currency": "usd"},
                },
                "truncated": False,
                "webhook_status": "pending",
                "webhook_status_code": None,
            },
        },
    },
    separators=(",", ":"),
)
signed = f"{webhook_id}.{timestamp}.{body}".encode()
signature = base64.b64encode(hmac.new(key, signed, hashlib.sha256).digest()).decode()

print(
    json.dumps(
        {
            "secret": "[REDACTED]",
            "headers": {
                "webhook-id": webhook_id,
                "webhook-timestamp": timestamp,
                "webhook-signature": f"v1,{signature}",
            },
            "body": body,
            "tampered_body": body.replace("Example", "Exampl3"),
        },
        indent=2,
    )
)
