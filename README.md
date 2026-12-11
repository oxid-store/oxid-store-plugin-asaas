# Plugin Asaas para o OxidStore

Cobra os pedidos da loja pelo [Asaas](https://www.asaas.com): **Pix** (QR code e copia e cola), **boleto** e **cartão de crédito**. No cartão, por padrão o cliente paga na página do Asaas, então o número do cartão nunca passa pela sua loja. Se você preferir, pode ligar o formulário de cartão no seu checkout (veja abaixo).

Tipo `payment`. Pede o nome e o CPF ou CNPJ de quem paga no checkout. Reembolso pela tela do pedido (Pix e cartão). Boleto ainda não: o Asaas o estorna por outra rota, que pede dados da conta do pagador.

## Instalação

1. No Asaas, crie uma chave de API (Integrações). Para testar, use a conta de **sandbox** (`sandbox.asaas.com`), que tem conta e chave próprias: chave de sandbox só funciona no ambiente sandbox.
2. No Admin do OxidStore, em `/admin/plugins`, envie `dist/asaas.oxid` (ou o arquivo da página de [Releases](../../releases)).
3. Escolha o ambiente (`sandbox` para testar, `production` para valer), cole a chave de API e invente um **token do webhook** com pelo menos 32 caracteres. Ative o plugin.
4. No Asaas, em Integrações, cadastre um **webhook de cobranças** apontando para `https://SUA-LOJA/api/v1/webhooks/plugins/asaas`, com o mesmo token no campo de token de autenticação, e marque os eventos de cobrança (`PAYMENT_RECEIVED`, `PAYMENT_CONFIRMED`, `PAYMENT_OVERDUE`, `PAYMENT_DELETED`, `PAYMENT_REFUNDED`, `PAYMENT_CHARGEBACK_REQUESTED`). Pedidos pagos são confirmados por ele.

## Como cada forma de pagar funciona

| Forma | O que o cliente vê |
| :--- | :--- |
| Pix | QR code e copia e cola, válidos até o fim do dia seguinte |
| Boleto | Link do boleto e linha digitável, vencimento em 3 dias |
| Cartão | Botão que abre a página de pagamento do Asaas (padrão), ou o formulário de cartão no checkout da loja |

Toda cobrança também traz `payment_url`, a página do Asaas, que serve para qualquer forma.

## Cartão no checkout da loja

Nas configurações do plugin, **Card payment** tem duas opções:

- `hosted` (padrão): o cliente paga na página do Asaas. O cartão nunca passa pela sua loja.
- `own_form`: o cliente digita o cartão no checkout da sua loja, sem sair do site. O cartão passa uma vez pelo servidor da loja até o Asaas, e o OxidStore e o plugin não o guardam, não o registram em log e não o repetem em erros. Use HTTPS e confira com o Asaas o que ele exige de quem recebe o cartão desse jeito.

Se o cartão for recusado, o pedido continua aguardando pagamento com o motivo, e o cliente tenta outro cartão na página do pedido. 

**Assinaturas.** Quando o cliente aceita, o Asaas devolve um token do cartão, a loja o guarda criptografado e cobra cada renovação com ele. Em produção a tokenização precisa ser liberada pelo atendimento do Asaas; sem a liberação, o cliente paga cada renovação pela página do pedido.

## Parcelamento no cartão

O dono define as faixas e os juros no Admin do OxidStore (Configurações, Parcelamento no cartão); o servidor da loja confere o número de parcelas e calcula os valores. O plugin só recebe o total a cobrar, que já inclui os juros, e o número de parcelas.

O manifest declara `"supports_installments": true`. A loja só oferece parcelamento quando o plugin de pagamento ativo declara isso, então é preciso um núcleo do OxidStore que conheça o campo. Núcleos mais antigos ignoram o campo e nunca enviam parcelas: o cartão continua cobrado à vista.

- À vista (1x): a cobrança leva só `value`.
- Parcelado: a cobrança leva `installmentCount` e `totalValue` (nunca `installmentValue` junto). O Asaas divide e põe a diferença de arredondamento na última parcela. O Asaas aceita até 21 parcelas em Visa e Mastercard e até 12 nas outras bandeiras.
- O pedido é acompanhado pelo id do parcelamento (`installment`): a primeira parcela confirmada marca o pedido como pago, e os avisos das outras parcelas não mudam nada. Uma parcela vencida ou apagada nunca cancela o pedido (a loja libera sozinha o pedido que não foi pago).
- Estorno de pedido parcelado: usa `POST /installments/{id}/refund`, com valor total ou parcial, e exige uma loja que envie `installments` no pedido de estorno.
- Cobranças de renovação (assinaturas) continuam à vista.

## O que o webhook faz

- `PAYMENT_RECEIVED` e `PAYMENT_CONFIRMED`: pedido pago.
- `PAYMENT_OVERDUE` e `PAYMENT_DELETED`: pedido cancelado e estoque liberado.
- `PAYMENT_REFUNDED`: o estorno vira um reembolso concluído no pedido (o pedido continua como está, e o reembolso aparece na tela do pedido).
- `PAYMENT_CHARGEBACK_REQUESTED`: o chargeback vira um reembolso **pendente**. Quando a disputa acabar, feche-o no Admin: concluído se o dinheiro foi perdido, falho se você ganhou.
- Em pedido parcelado, os avisos de qualquer parcela são ligados ao parcelamento, e `PAYMENT_OVERDUE` e `PAYMENT_DELETED` são ignorados.
- Outros eventos são ignorados. Um aviso sem o token certo é recusado.

## Segurança

- O ambiente padrão é o sandbox: só cobra de verdade se você escolher `production`.
- A chave de API e o token do webhook ficam criptografados no OxidStore.
- Nome e CPF ou CNPJ são dados pessoais: o plugin não os registra em log nem os repete em mensagens de erro.

## Desenvolvimento

```sh
./build.sh          # gera dist/asaas.oxid usando só o Docker
```

Os testes (`cargo test`) cobrem a cobrança com cartão, o parcelamento, as datas, o valor em reais, o mapa de eventos, a comparação do token e as mensagens de erro. A chamada real ao Asaas precisa de uma chave de sandbox.

## Versões

A versão de `manifest.json` e a de `Cargo.toml` andam juntas. Uma tag `vX.Y.Z` publica o `.oxid` numa release; o fluxo confere se a tag é igual à versão do manifesto.
