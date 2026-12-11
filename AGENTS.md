# Asaas payment plugin

Type `payment`. Charges the store's orders through Asaas.

- `create_payment`: finds or creates the Asaas customer by CPF or CNPJ (Asaas does not e-mail the
  customer: the store does), creates the charge with the way to pay the customer chose (`pix`,
  `boleto` or `credit_card`) and returns what the checkout shows. Pix returns the QR code and the
  copy-and-paste code; boleto returns the slip link and the digitable line; credit card returns the
  Asaas payment page, so no card number ever passes through the store. When the `card_checkout`
  setting is `own_form` the core sends the card typed in the checkout (`order.card`) with
  `remote_ip` and `payer_address`; the charge carries `creditCard` and `creditCardHolderInfo`. The
  card is never stored, logged or put in an error message, and the token is returned only when the store asks (`save_card`, for a subscription). With
  `card_token` the renewal is charged with `creditCardToken` and the saved IP address. Every charge also carries
  `payment_url`, the Asaas page, which works for all methods.
- `manifest.json` declares `"supports_installments": true`: the core offers installments only through a payment
  plugin that declares it, so keep it only while the card charge really splits by `order.installments`. It needs
  a core that knows the flag; older cores ignore it and never send installments (the charge stays in full).
- Card installments: when `order.installments > 1` and the method is `credit_card`, the charge carries
  `installmentCount` and `totalValue` (the core's `total_cents`, fee included), never `installmentValue`;
  in full it carries only `value`. The intent's `external_id` is the Asaas installment plan id
  (`installment`), so the webhooks of every installment find the order. A plan's `PAYMENT_OVERDUE` and
  `PAYMENT_DELETED` are ignored; later confirmed installments are idempotent in the core. Refunds of a
  plan use `POST /installments/{id}/refund` when the refund input has `installments > 1`.
- `handle_webhook`: checks the `asaas-access-token` header against the webhook token in the settings
  (a request without it is refused), then maps `PAYMENT_RECEIVED` and `PAYMENT_CONFIRMED` to paid and
  `PAYMENT_OVERDUE` and `PAYMENT_DELETED` to canceled, `PAYMENT_REFUNDED` to refunded and
  `PAYMENT_CHARGEBACK_REQUESTED` to chargeback_opened (both need a core that knows those actions).
  Other events are ignored.
- `refund_payment`: asks Asaas to refund the charge. Boleto charges cannot be refunded through the
  API: the refund fails with Asaas's reason and the owner does it in Asaas.
- The `environment` setting defaults to the sandbox. The plugin never charges real money unless
  `production` is chosen.
- Needs `requires_document`: the checkout collects the payer's name and CPF or CNPJ. They are
  personal data: nothing in this plugin logs them or repeats them in an error.
